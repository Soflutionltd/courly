//! Action resolution: Intent + UI context → resolved operation or toggle plan.
//!
//! This module is the single point where user intent is collapsed into
//! a concrete, unambiguous mail operation. Toggle directions, source
//! folders, and spam direction are resolved here - not scattered across
//! dispatch code.
//!
//! Toggle intents that require per-thread state are represented as
//! `ResolveOutcome::PerThreadToggle`, NOT as fake resolved operations.

use rust_i18n::t;
use service_api::actions::{ActionOutcome, FolderId, LabelGroupId, LabelId, MailOperation};

pub use crate::ui::thread_list::HiddenThreads;

// ── Intent ──────────────────────────────────────────────

/// Raw user intent. Carries inline parameters but no resolved context.
#[derive(Debug, Clone)]
pub enum MailActionIntent {
    Archive,
    Trash,
    PermanentDelete,
    ToggleSpam,
    ToggleStar,
    ToggleRead,
    TogglePin,
    ToggleMute,
    MoveToFolder { folder_id: FolderId },
    // Per-account label intents. The message UI MUST NOT construct these:
    // user-facing apply/remove targets `ApplyLabelGroup` / `RemoveLabelGroup`
    // only. These variants exist solely for (a) Settings-side per-account
    // label management and (b) symmetric undo round-tripping through
    // `MailUndoPayload`. Wiring a context menu item to either is a
    // regression.
    AddLabel { label_id: LabelId },
    RemoveLabel { label_id: LabelId },
    ApplyLabelGroup { group_id: LabelGroupId },
    RemoveLabelGroup { group_id: LabelGroupId },
    Snooze { until: i64 },
    Unsubscribe,
}

impl MailActionIntent {
    /// Moving to Archive, Trash or Junk runs the provider's own operation
    /// for it; any other folder is a plain move.
    pub fn move_to(folder_id: FolderId) -> Self {
        match folder_id.as_str() {
            "archive" => Self::Archive,
            "TRASH" => Self::Trash,
            "SPAM" => Self::ToggleSpam,
            _ => Self::MoveToFolder { folder_id },
        }
    }
}

/// Canonical id of the Trash folder of every account.
const TRASH_FOLDER_ID: &str = "TRASH";

fn is_trash_folder(folder_id: &FolderId) -> bool {
    folder_id.as_str() == TRASH_FOLDER_ID
}

// ── UI Context ──────────────────────────────────────────

/// UI state captured at resolution time. This is the contract between
/// the UI layer and action resolution - everything the resolver needs
/// to collapse ambiguity.
#[derive(Debug, Clone)]
pub struct UiContext {
    /// The sidebar's current selection.
    pub selection: types::SidebarSelection,
}

// ── Compensation ────────────────────────────────────────

/// Undo/recovery metadata captured at resolution time.
/// Never sent to core - lives in app crate only.
///
/// Only carries data that is NOT already in the `MailOperation`.
/// MoveToFolder source is in the operation (needed for local mutation).
/// Labels, toggles, and snooze derive undo from the operation itself.
/// Only Trash source is truly compensation-only (trash_local doesn't use it).
#[derive(Debug, Clone)]
pub enum CompensationContext {
    /// No extra compensation data needed. Undo (if applicable) is derivable
    /// from the operation: reverse a label add/remove, invert a toggle, etc.
    None,
    /// Source folder for undo-trash. trash_local doesn't need this for
    /// execution - it adds the TRASH label regardless. But undo needs to
    /// know where the thread came from to move it back.
    SourceFolder(Option<FolderId>),
}

// ── Resolved Intent ─────────────────────────────────────

/// Fully resolved intent: a pure operation + compensation metadata.
#[derive(Debug, Clone)]
pub struct ResolvedIntent {
    /// What core executes. Pure semantics.
    pub operation: MailOperation,
    /// What undo needs beyond the operation.
    pub compensation: CompensationContext,
}

// ── Toggle identification ───────────────────────────────

/// Which boolean field a toggle operates on. Used by `build_execution_plan`
/// to read prior state, compute per-thread operations, and record typed
/// optimistic mutations.
#[derive(Debug, Clone, Copy)]
pub enum ToggleField {
    Star,
    Read,
    Pin,
    Mute,
}

// ── Resolve outcome ─────────────────────────────────────

/// Result of resolving a user intent. Three distinct states - no overloaded
/// `Option` or implicit valid combinations.
#[derive(Debug, Clone)]
pub enum ResolveOutcome {
    /// Fully resolved - same operation for all targets.
    Resolved(ResolvedIntent),
    /// Toggle - requires per-thread state to resolve direction.
    PerThreadToggle {
        field: ToggleField,
        compensation: CompensationContext,
    },
    /// Fire-and-forget - no core operation (e.g., Unsubscribe).
    NoOp,
}

// ── Optimistic mutations ────────────────────────────────

/// What was flipped in the UI before execution. Typed per field.
///
/// Phase C builds `MailUndoPayload` from `MailOperation` +
/// `CompensationContext` + `OptimisticMutation` without re-reading UI state.
#[derive(Debug, Clone)]
#[allow(clippy::enum_variant_names)] // intentional: each variant sets a distinct boolean flag
pub enum OptimisticMutation {
    SetStarred {
        account_id: String,
        thread_id: String,
        previous: bool,
    },
    SetRead {
        account_id: String,
        thread_id: String,
        previous: bool,
    },
    SetPinned {
        account_id: String,
        thread_id: String,
        previous: bool,
    },
    SetMuted {
        account_id: String,
        thread_id: String,
        previous: bool,
    },
}

// ── Completion behavior ─────────────────────────────────

/// How the UI should handle an action's completion.
/// Derived from `MailOperation` via exhaustive match - compiler forces
/// a decision for every variant.
#[derive(Debug, Clone)]
pub struct CompletionBehavior {
    pub view_effect: ViewEffect,
    pub post_success: PostSuccessEffect,
    pub undo: UndoBehavior,
    /// Translation key of the toast text shown on success.
    pub success_key: &'static str,
}

impl CompletionBehavior {
    pub fn success_label(&self) -> String {
        t!(self.success_key).into_owned()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewEffect {
    Stays,
    LeavesCurrentView,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostSuccessEffect {
    None,
    RefreshNav,
    RefreshJunk,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndoBehavior {
    Irreversible,
    Reversible,
}

/// Derive completion behavior from a mail operation (exhaustive match).
/// Lives in the app crate because view effects, toast text, and undo
/// policy are UI concerns - core's MailOperation should not know about them.
///
/// All operations in a plan share the same behavior class even when
/// concrete values differ (e.g., SetStarred { to: true } and
/// SetStarred { to: false } produce the same behavior).
pub fn completion_behavior(op: &MailOperation) -> CompletionBehavior {
    match op {
        MailOperation::Archive => CompletionBehavior {
            view_effect: ViewEffect::LeavesCurrentView,
            post_success: PostSuccessEffect::None,
            undo: UndoBehavior::Reversible,
            success_key: "main.action.archived",
        },
        MailOperation::Trash => CompletionBehavior {
            view_effect: ViewEffect::LeavesCurrentView,
            post_success: PostSuccessEffect::None,
            undo: UndoBehavior::Reversible,
            success_key: "main.action.moved_to_trash",
        },
        MailOperation::PermanentDelete => CompletionBehavior {
            view_effect: ViewEffect::LeavesCurrentView,
            post_success: PostSuccessEffect::None,
            undo: UndoBehavior::Irreversible,
            success_key: "main.action.permanently_deleted",
        },
        MailOperation::RestoreSender { .. } => CompletionBehavior {
            view_effect: ViewEffect::LeavesCurrentView,
            post_success: PostSuccessEffect::None,
            undo: UndoBehavior::Irreversible,
            success_key: "main.action.sender_restored",
        },
        MailOperation::SetSpam { .. } => CompletionBehavior {
            view_effect: ViewEffect::LeavesCurrentView,
            post_success: PostSuccessEffect::None,
            undo: UndoBehavior::Reversible,
            success_key: "main.action.spam_toggled",
        },
        MailOperation::SetStarred { .. } => CompletionBehavior {
            view_effect: ViewEffect::Stays,
            post_success: PostSuccessEffect::None,
            undo: UndoBehavior::Reversible,
            success_key: "main.action.star_toggled",
        },
        MailOperation::SetRead { .. } => CompletionBehavior {
            view_effect: ViewEffect::Stays,
            post_success: PostSuccessEffect::RefreshNav,
            undo: UndoBehavior::Reversible,
            success_key: "main.action.read_toggled",
        },
        MailOperation::SetPinned { .. } => CompletionBehavior {
            view_effect: ViewEffect::Stays,
            post_success: PostSuccessEffect::None,
            undo: UndoBehavior::Reversible,
            success_key: "main.action.pin_toggled",
        },
        MailOperation::SetMuted { .. } => CompletionBehavior {
            view_effect: ViewEffect::Stays,
            post_success: PostSuccessEffect::None,
            undo: UndoBehavior::Reversible,
            success_key: "main.action.mute_toggled",
        },
        MailOperation::MoveToFolder { dest, .. } => CompletionBehavior {
            view_effect: ViewEffect::LeavesCurrentView,
            post_success: PostSuccessEffect::None,
            undo: UndoBehavior::Reversible,
            success_key: if is_trash_folder(dest) {
                "main.action.moved_to_trash"
            } else {
                "main.action.moved_to_folder"
            },
        },
        MailOperation::AddLabel { .. } => CompletionBehavior {
            view_effect: ViewEffect::Stays,
            post_success: PostSuccessEffect::None,
            undo: UndoBehavior::Reversible,
            success_key: "main.action.label_applied",
        },
        MailOperation::RemoveLabel { .. } => CompletionBehavior {
            view_effect: ViewEffect::Stays,
            post_success: PostSuccessEffect::None,
            undo: UndoBehavior::Reversible,
            success_key: "main.action.label_removed",
        },
        MailOperation::ApplyLabelGroup { .. } => CompletionBehavior {
            view_effect: ViewEffect::Stays,
            post_success: PostSuccessEffect::None,
            undo: UndoBehavior::Reversible,
            success_key: "main.action.label_applied",
        },
        MailOperation::RemoveLabelGroup { .. } => CompletionBehavior {
            view_effect: ViewEffect::Stays,
            post_success: PostSuccessEffect::None,
            undo: UndoBehavior::Reversible,
            success_key: "main.action.label_removed",
        },
        MailOperation::Snooze { .. } => CompletionBehavior {
            view_effect: ViewEffect::LeavesCurrentView,
            post_success: PostSuccessEffect::None,
            undo: UndoBehavior::Reversible,
            success_key: "main.action.snoozed",
        },
        // Phase 2 task 14: Unsnooze is the inverse of Snooze, dispatched
        // by the undo path. View stays on the inbox (the thread
        // re-enters it); not user-reversible (clicking undo on an undo
        // would just resnooze, but we don't surface that in the UI -
        // the original undo entry already matches the original snooze).
        MailOperation::Unsnooze => CompletionBehavior {
            view_effect: ViewEffect::Stays,
            post_success: PostSuccessEffect::RefreshNav,
            undo: UndoBehavior::Irreversible,
            success_key: "main.action.unsnoozed",
        },
    }
}

// ── Undo payload ────────────────────────────────────────

/// Mail-domain undo compensation data. Lives in app crate.
/// No `description()` method - description is set at push time on `UndoEntry` (C3).
#[derive(Debug, Clone)]
pub enum MailUndoPayload {
    Archive {
        account_id: String,
        thread_ids: Vec<String>,
    },
    Trash {
        account_id: String,
        thread_ids: Vec<String>,
        source: Option<FolderId>,
    },
    MoveToFolder {
        account_id: String,
        thread_ids: Vec<String>,
        /// The folder the threads left, where the undo puts them back.
        source: FolderId,
        /// The folder they went to. The undo takes back the messages
        /// filed there, which are the ones the move took, and no other
        /// message of the conversation.
        moved_to: FolderId,
    },
    SetSpam {
        account_id: String,
        thread_ids: Vec<String>,
        was_spam: bool,
    },
    SetStarred {
        account_id: String,
        thread_ids: Vec<String>,
        was_starred: bool,
    },
    SetRead {
        account_id: String,
        thread_ids: Vec<String>,
        was_read: bool,
    },
    SetPinned {
        account_id: String,
        thread_ids: Vec<String>,
        was_pinned: bool,
    },
    SetMuted {
        account_id: String,
        thread_ids: Vec<String>,
        was_muted: bool,
    },
    AddLabel {
        account_id: String,
        thread_ids: Vec<String>,
        label_id: LabelId,
    },
    RemoveLabel {
        account_id: String,
        thread_ids: Vec<String>,
        label_id: LabelId,
    },
    ApplyLabelGroup {
        account_id: String,
        thread_ids: Vec<String>,
        group_id: LabelGroupId,
    },
    RemoveLabelGroup {
        account_id: String,
        thread_ids: Vec<String>,
        group_id: LabelGroupId,
    },
    Snooze {
        account_id: String,
        thread_ids: Vec<String>,
    },
}

/// Compute a direction-aware undo description from undo payloads.
/// More informative than just success_label - e.g., "Starred" vs "Unstarred"
/// instead of generic "Star toggled".
pub fn undo_description(payloads: &[MailUndoPayload]) -> String {
    if payloads.is_empty() {
        return String::new();
    }
    let thread_count = |key_one: &'static str, key_other: &'static str, count: usize| {
        if count == 1 {
            t!(key_one, count = count)
        } else {
            t!(key_other, count = count)
        }
    };
    match &payloads[0] {
        MailUndoPayload::Archive { thread_ids, .. } => thread_count(
            "main.undo.archived_one",
            "main.undo.archived_other",
            thread_ids.len(),
        ),
        MailUndoPayload::Trash { thread_ids, .. } => thread_count(
            "main.undo.trashed_one",
            "main.undo.trashed_other",
            thread_ids.len(),
        ),
        MailUndoPayload::MoveToFolder {
            thread_ids,
            moved_to,
            ..
        } if is_trash_folder(moved_to) => thread_count(
            "main.undo.trashed_one",
            "main.undo.trashed_other",
            thread_ids.len(),
        ),
        MailUndoPayload::MoveToFolder { thread_ids, .. } => thread_count(
            "main.undo.moved_one",
            "main.undo.moved_other",
            thread_ids.len(),
        ),
        MailUndoPayload::SetSpam { was_spam, .. } => {
            if *was_spam {
                t!("main.undo.removed_from_spam")
            } else {
                t!("main.undo.marked_as_spam")
            }
        }
        MailUndoPayload::SetStarred { was_starred, .. } => {
            if *was_starred {
                t!("main.undo.unstarred")
            } else {
                t!("main.undo.starred")
            }
        }
        MailUndoPayload::SetRead { was_read, .. } => {
            if *was_read {
                t!("main.undo.marked_as_unread")
            } else {
                t!("main.undo.marked_as_read")
            }
        }
        MailUndoPayload::SetPinned { was_pinned, .. } => {
            if *was_pinned {
                t!("main.undo.unpinned")
            } else {
                t!("main.undo.pinned")
            }
        }
        MailUndoPayload::SetMuted { was_muted, .. } => {
            if *was_muted {
                t!("main.undo.unmuted")
            } else {
                t!("main.undo.muted")
            }
        }
        MailUndoPayload::AddLabel { .. } => t!("main.undo.added_label"),
        MailUndoPayload::RemoveLabel { .. } | MailUndoPayload::RemoveLabelGroup { .. } => {
            t!("main.undo.removed_label")
        }
        MailUndoPayload::ApplyLabelGroup { .. } => t!("main.undo.applied_label"),
        MailUndoPayload::Snooze { .. } => t!("main.undo.snoozed"),
    }
    .into_owned()
}

// ── Toast formatting ────────────────────────────────────

/// Generate user-facing toast text from completion behavior + outcomes.
/// All string policy centralized here - the completion handler delegates
/// entirely to this function.
pub fn format_outcome_toast(behavior: &CompletionBehavior, outcomes: &[ActionOutcome]) -> String {
    let total = outcomes.len();
    let succeeded = outcomes
        .iter()
        .filter(|o| o.is_success() || o.is_local_only() || o.is_noop())
        .count();
    let failed = outcomes.iter().filter(|o| o.is_failed()).count();
    let any_local_only = outcomes.iter().any(ActionOutcome::is_local_only);

    let action = behavior.success_label();
    if failed == total {
        t!("main.action.toast_failed", action = action).into_owned()
    } else if failed > 0 {
        t!(
            "main.action.toast_partial",
            action = action,
            succeeded = succeeded,
            total = total,
            failed = failed
        )
        .into_owned()
    } else if any_local_only {
        t!("main.action.toast_local_only", action = action).into_owned()
    } else {
        action
    }
}

// ── Undo payload construction ───────────────────────────

/// Build undo payloads from a completed plan + outcomes (C2: no UI re-read).
///
/// Returns empty vec for irreversible actions or all-failed outcomes.
/// For toggles: groups by (account_id, previous_value).
/// For non-toggles: groups by account_id.
/// C5: skips Trash undo when source is None.
/// C4: all payloads go in one UndoEntry (caller handles that).
pub fn build_undo_payloads(
    plan: &ActionExecutionPlan,
    outcomes: &[ActionOutcome],
) -> Vec<MailUndoPayload> {
    if matches!(plan.behavior.undo, UndoBehavior::Irreversible) {
        return Vec::new();
    }
    if outcomes.iter().all(ActionOutcome::is_failed) {
        return Vec::new();
    }

    if !plan.optimistic.is_empty() {
        // Toggle path: group by (account_id, previous)
        build_toggle_undo_payloads(plan, outcomes)
    } else {
        // Non-toggle path: group by account_id
        build_standard_undo_payloads(plan, outcomes)
    }
}

fn build_toggle_undo_payloads(
    plan: &ActionExecutionPlan,
    outcomes: &[ActionOutcome],
) -> Vec<MailUndoPayload> {
    use std::collections::BTreeMap;

    // BTreeMap for deterministic payload order (C8).
    let mut by_key: BTreeMap<(&str, bool), Vec<String>> = BTreeMap::new();
    for (mutation, outcome) in plan.optimistic.iter().zip(outcomes.iter()) {
        if !(outcome.is_success() || outcome.is_local_only()) {
            continue;
        }
        let (account_id, thread_id, previous) = match mutation {
            OptimisticMutation::SetStarred {
                account_id,
                thread_id,
                previous,
            }
            | OptimisticMutation::SetRead {
                account_id,
                thread_id,
                previous,
            }
            | OptimisticMutation::SetPinned {
                account_id,
                thread_id,
                previous,
            }
            | OptimisticMutation::SetMuted {
                account_id,
                thread_id,
                previous,
            } => (account_id.as_str(), thread_id.clone(), *previous),
        };
        by_key
            .entry((account_id, previous))
            .or_default()
            .push(thread_id);
    }

    // Determine which toggle type from the first optimistic mutation
    let first_mutation = &plan.optimistic[0];
    by_key
        .into_iter()
        .map(|((account_id, prev), thread_ids)| match first_mutation {
            OptimisticMutation::SetStarred { .. } => MailUndoPayload::SetStarred {
                account_id: account_id.to_string(),
                thread_ids,
                was_starred: prev,
            },
            OptimisticMutation::SetRead { .. } => MailUndoPayload::SetRead {
                account_id: account_id.to_string(),
                thread_ids,
                was_read: prev,
            },
            OptimisticMutation::SetPinned { .. } => MailUndoPayload::SetPinned {
                account_id: account_id.to_string(),
                thread_ids,
                was_pinned: prev,
            },
            OptimisticMutation::SetMuted { .. } => MailUndoPayload::SetMuted {
                account_id: account_id.to_string(),
                thread_ids,
                was_muted: prev,
            },
        })
        .collect()
}

fn build_standard_undo_payloads(
    plan: &ActionExecutionPlan,
    outcomes: &[ActionOutcome],
) -> Vec<MailUndoPayload> {
    use std::collections::BTreeMap;

    // BTreeMap for deterministic payload order (C8).
    let mut by_account: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for ((account_id, thread_id, _), outcome) in plan.operations.iter().zip(outcomes.iter()) {
        if !(outcome.is_success() || outcome.is_local_only()) {
            continue;
        }
        by_account
            .entry(account_id.as_str())
            .or_default()
            .push(thread_id.clone());
    }

    // Use first operation to determine action type
    let first_op = &plan.operations[0].2;
    by_account
        .into_iter()
        .filter_map(|(account_id, thread_ids)| {
            let account_id = account_id.to_string();
            match first_op {
                MailOperation::Archive => Some(MailUndoPayload::Archive {
                    account_id,
                    thread_ids,
                }),
                MailOperation::Trash => {
                    // C5: skip if source unknown
                    let source = match &plan.compensation {
                        CompensationContext::SourceFolder(s) => s.clone(),
                        CompensationContext::None => None,
                    };
                    source.as_ref()?;
                    Some(MailUndoPayload::Trash {
                        account_id,
                        thread_ids,
                        source,
                    })
                }
                MailOperation::MoveToFolder { dest, source } => {
                    let source = source.clone()?;
                    Some(MailUndoPayload::MoveToFolder {
                        account_id,
                        thread_ids,
                        source,
                        moved_to: dest.clone(),
                    })
                }
                MailOperation::SetSpam { to } => Some(MailUndoPayload::SetSpam {
                    account_id,
                    thread_ids,
                    was_spam: !to,
                }),
                MailOperation::AddLabel { label_id } => Some(MailUndoPayload::AddLabel {
                    account_id,
                    thread_ids,
                    label_id: label_id.clone(),
                }),
                MailOperation::RemoveLabel { label_id } => Some(MailUndoPayload::RemoveLabel {
                    account_id,
                    thread_ids,
                    label_id: label_id.clone(),
                }),
                MailOperation::ApplyLabelGroup { group_id } => {
                    Some(MailUndoPayload::ApplyLabelGroup {
                        account_id,
                        thread_ids,
                        group_id: *group_id,
                    })
                }
                MailOperation::RemoveLabelGroup { group_id } => {
                    Some(MailUndoPayload::RemoveLabelGroup {
                        account_id,
                        thread_ids,
                        group_id: *group_id,
                    })
                }
                MailOperation::Snooze { .. } => Some(MailUndoPayload::Snooze {
                    account_id,
                    thread_ids,
                }),
                // Toggles use the optimistic path, PermanentDelete is irreversible
                _ => None,
            }
        })
        .collect()
}

// ── Execution plan ──────────────────────────────────────

/// Everything needed to execute an action and handle its completion.
/// Built from a `ResolveOutcome` + selected threads.
#[derive(Debug, Clone)]
pub struct ActionExecutionPlan {
    /// Per-target operations - always a flat vec, even for uniform actions.
    /// `operations[i]` corresponds to `outcomes[i]` after execution.
    pub operations: Vec<(String, String, MailOperation)>,
    /// Completion behavior - set at construction, read by completion handler (C1).
    pub behavior: CompletionBehavior,
    /// Compensation context from resolution (Trash source folder).
    pub compensation: CompensationContext,
    /// Optimistic UI mutations applied (toggles only). Empty for non-toggles.
    pub optimistic: Vec<OptimisticMutation>,
    /// Threads taken out of the list up front because the action moves
    /// them out of the current view.
    pub hidden: HiddenThreads,
    /// How this plan can be performed again once undone.
    pub replay: Replay,
    /// The messages each target thread's operation is aimed at, when the
    /// list shows one row per message and the operation can reach single
    /// messages. A thread absent from it is acted on whole.
    pub messages: MessageTargets,
}

/// The messages an action is aimed at, by `(account id, thread id)`: a
/// list showing one row per message acts on the messages of the rows
/// selected, not on their whole conversations.
pub type MessageTargets = std::collections::BTreeMap<(String, String), Vec<String>>;

/// Whether `op` can be aimed at some messages of a conversation. Labels,
/// pin, mute and snooze belong to the conversation itself.
pub fn aims_at_messages(op: &MailOperation) -> bool {
    match op {
        MailOperation::Archive
        | MailOperation::Trash
        | MailOperation::PermanentDelete
        | MailOperation::RestoreSender { .. }
        | MailOperation::SetSpam { .. }
        | MailOperation::SetStarred { .. }
        | MailOperation::SetRead { .. }
        | MailOperation::MoveToFolder { .. } => true,
        MailOperation::SetPinned { .. }
        | MailOperation::SetMuted { .. }
        | MailOperation::AddLabel { .. }
        | MailOperation::RemoveLabel { .. }
        | MailOperation::ApplyLabelGroup { .. }
        | MailOperation::RemoveLabelGroup { .. }
        | MailOperation::Snooze { .. }
        | MailOperation::Unsnooze => false,
    }
}

/// `messages` limited to the threads of one account.
pub fn messages_of_account(messages: &MessageTargets, account_id: &str) -> MessageTargets {
    messages
        .iter()
        .filter(|((account, _), _)| account == account_id)
        .map(|(key, ids)| (key.clone(), ids.clone()))
        .collect()
}

/// What redo needs: the intent as the user gave it and the threads it was
/// given for. Replaying it runs the very path the first click ran, so the
/// list, the server and the next undo all follow as they did then.
#[derive(Debug, Clone)]
pub struct RedoAction {
    pub intent: MailActionIntent,
    pub threads: Vec<(String, String)>,
    /// The messages of those threads the action was aimed at.
    pub messages: MessageTargets,
}

/// What an undo entry keeps besides its inverse payloads.
#[derive(Debug, Clone, Default)]
pub struct UndoContext {
    /// The intent that performs the action again once undone.
    pub redo: Option<RedoAction>,
    /// The messages the action was aimed at: its inverse aims at them too.
    pub messages: MessageTargets,
}

/// Whether a plan can be redone after its undo, and whether it is itself a
/// redo (which keeps the rest of the redo list).
#[derive(Debug, Clone, Default)]
pub enum Replay {
    /// An inverse plan, or one built outside the action intents.
    #[default]
    None,
    /// A plan the user asked for.
    Fresh(RedoAction),
    /// A plan performed again by redo.
    Redone(RedoAction),
}

impl Replay {
    /// The same replay, limited to the threads of one account, for a plan
    /// split per account.
    #[must_use]
    pub fn for_account(&self, account_id: &str) -> Self {
        let limit = |action: &RedoAction| RedoAction {
            intent: action.intent.clone(),
            threads: action
                .threads
                .iter()
                .filter(|(account, _)| account == account_id)
                .cloned()
                .collect(),
            messages: messages_of_account(&action.messages, account_id),
        };
        match self {
            Self::None => Self::None,
            Self::Fresh(action) => Self::Fresh(limit(action)),
            Self::Redone(action) => Self::Redone(limit(action)),
        }
    }
}

// ── Resolution ──────────────────────────────────────────

/// Resolve a user intent into a concrete outcome using UI context.
///
/// This is the single place where:
/// - Spam direction is decided (ToggleSpam → SetSpam { to: true/false })
/// - Source folders are captured (Trash, MoveToFolder)
/// - Toggles are identified for per-thread planning
/// - Fire-and-forget intents are classified
pub fn resolve_intent(intent: MailActionIntent, ctx: &UiContext) -> ResolveOutcome {
    match intent {
        MailActionIntent::Archive => ResolveOutcome::Resolved(ResolvedIntent {
            operation: MailOperation::Archive,
            compensation: CompensationContext::None,
        }),
        MailActionIntent::Trash => {
            let source = ctx.selection.source_folder_for_undo();
            match source {
                // Deleted from a folder, a conversation leaves that folder
                // only, as in Outlook: the mails received go to the trash,
                // the replies sent stay in Sent. It is a move from that
                // folder to the trash, which names the folder it leaves.
                Some(source) if !is_trash_folder(&source) => {
                    ResolveOutcome::Resolved(ResolvedIntent {
                        operation: MailOperation::MoveToFolder {
                            dest: FolderId::from(TRASH_FOLDER_ID),
                            source: Some(source),
                        },
                        compensation: CompensationContext::None,
                    })
                }
                // From a view that is no folder (a search, starred mail, a
                // label), the whole conversation goes.
                source => ResolveOutcome::Resolved(ResolvedIntent {
                    operation: MailOperation::Trash,
                    compensation: CompensationContext::SourceFolder(source),
                }),
            }
        }
        MailActionIntent::PermanentDelete => ResolveOutcome::Resolved(ResolvedIntent {
            operation: MailOperation::PermanentDelete,
            compensation: CompensationContext::None,
        }),
        MailActionIntent::ToggleSpam => {
            let is_in_spam = ctx.selection.is_spam();
            ResolveOutcome::Resolved(ResolvedIntent {
                operation: MailOperation::SetSpam { to: !is_in_spam },
                compensation: CompensationContext::None,
            })
        }
        MailActionIntent::ToggleStar => ResolveOutcome::PerThreadToggle {
            field: ToggleField::Star,
            compensation: CompensationContext::None,
        },
        MailActionIntent::ToggleRead => ResolveOutcome::PerThreadToggle {
            field: ToggleField::Read,
            compensation: CompensationContext::None,
        },
        MailActionIntent::TogglePin => ResolveOutcome::PerThreadToggle {
            field: ToggleField::Pin,
            compensation: CompensationContext::None,
        },
        MailActionIntent::ToggleMute => ResolveOutcome::PerThreadToggle {
            field: ToggleField::Mute,
            compensation: CompensationContext::None,
        },
        MailActionIntent::MoveToFolder { folder_id } => {
            let source = ctx.selection.source_folder_for_undo();
            ResolveOutcome::Resolved(ResolvedIntent {
                operation: MailOperation::MoveToFolder {
                    dest: folder_id,
                    source,
                },
                compensation: CompensationContext::None,
            })
        }
        MailActionIntent::AddLabel { label_id } => ResolveOutcome::Resolved(ResolvedIntent {
            operation: MailOperation::AddLabel { label_id },
            compensation: CompensationContext::None,
        }),
        MailActionIntent::RemoveLabel { label_id } => ResolveOutcome::Resolved(ResolvedIntent {
            operation: MailOperation::RemoveLabel { label_id },
            compensation: CompensationContext::None,
        }),
        MailActionIntent::ApplyLabelGroup { group_id } => {
            ResolveOutcome::Resolved(ResolvedIntent {
                operation: MailOperation::ApplyLabelGroup { group_id },
                compensation: CompensationContext::None,
            })
        }
        MailActionIntent::RemoveLabelGroup { group_id } => {
            ResolveOutcome::Resolved(ResolvedIntent {
                operation: MailOperation::RemoveLabelGroup { group_id },
                compensation: CompensationContext::None,
            })
        }
        MailActionIntent::Snooze { until } => ResolveOutcome::Resolved(ResolvedIntent {
            operation: MailOperation::Snooze { until },
            compensation: CompensationContext::None,
        }),
        MailActionIntent::Unsubscribe => ResolveOutcome::NoOp,
    }
}

// ── Per-target planning ─────────────────────────────────

/// Build an execution plan from a resolve outcome + selected threads.
///
/// For `Resolved`: every thread gets the same operation.
/// For `PerThreadToggle`: reads per-thread state, computes per-thread
/// operations, records typed optimistic mutations, then flips UI - in
/// that strict order per thread.
///
/// Returns `None` only for `NoOp` (fire-and-forget intents like Unsubscribe).
pub fn build_execution_plan(
    outcome: ResolveOutcome,
    threads: &[(String, String)],
    messages: &MessageTargets,
    thread_list: &mut crate::ui::thread_list::ThreadList,
) -> Option<ActionExecutionPlan> {
    match outcome {
        ResolveOutcome::Resolved(resolved) => {
            let behavior = completion_behavior(&resolved.operation);
            // The messages go with the operation only when it can reach
            // single messages; otherwise it takes their conversations.
            let messages = if aims_at_messages(&resolved.operation) {
                messages.clone()
            } else {
                MessageTargets::new()
            };
            let operations = threads
                .iter()
                .map(|(a, t)| (a.clone(), t.clone(), resolved.operation.clone()))
                .collect();
            let hidden = if behavior.view_effect == ViewEffect::LeavesCurrentView {
                thread_list.hide_rows(threads, &messages)
            } else {
                HiddenThreads::default()
            };
            Some(ActionExecutionPlan {
                operations,
                behavior,
                compensation: resolved.compensation,
                optimistic: vec![],
                hidden,
                replay: Replay::None,
                messages,
            })
        }
        ResolveOutcome::PerThreadToggle {
            field,
            compensation,
        } => {
            // C1: to value doesn't affect behavior class
            let behavior = completion_behavior(&toggle_to_operation(field, true));
            let messages = if aims_at_messages(&toggle_to_operation(field, true)) {
                messages.clone()
            } else {
                MessageTargets::new()
            };
            let mut operations = Vec::with_capacity(threads.len());
            let mut optimistic = Vec::with_capacity(threads.len());

            for (account_id, thread_id) in threads {
                let key = (account_id.clone(), thread_id.clone());
                let only = messages.get(&key);
                // The rows the toggle flips: every row of the thread, or
                // the rows of the messages it is aimed at.
                let mut rows = thread_list.threads.iter_mut().filter(|t| {
                    t.account_id == *account_id
                        && t.id == *thread_id
                        && only.is_none_or(|ids| {
                            t.message_id.as_ref().is_some_and(|id| ids.contains(id))
                        })
                });

                if let Some(t) = rows.next() {
                    // I2: strict ordering - read prior, compute op, record mutation, flip UI
                    let previous = read_toggle_field(field, t);
                    let new_value = !previous;
                    operations.push((
                        account_id.clone(),
                        thread_id.clone(),
                        toggle_to_operation(field, new_value),
                    ));
                    optimistic.push(toggle_to_mutation(
                        field,
                        account_id.clone(),
                        thread_id.clone(),
                        previous,
                    ));
                    write_toggle_field(field, t, new_value);
                    for t in rows {
                        write_toggle_field(field, t, new_value);
                    }
                } else {
                    // Thread not in list (concurrent removal). Skip entirely -
                    // don't fabricate an operation or mutation. operations and
                    // optimistic stay aligned (both skip this thread).
                    log::debug!(
                        "build_execution_plan: toggle target {account_id}/{thread_id} not found in thread list, skipping"
                    );
                }
            }
            // A pinned mail goes up to the pinned group at the click, an
            // unpinned one back among the others, without waiting for the
            // list to reload.
            if matches!(field, ToggleField::Pin) {
                thread_list.reorder_pins();
            }

            Some(ActionExecutionPlan {
                operations,
                behavior,
                compensation,
                optimistic,
                hidden: HiddenThreads::default(),
                replay: Replay::None,
                messages,
            })
        }
        ResolveOutcome::NoOp => None,
    }
}

// ── Toggle helpers ──────────────────────────────────────

fn read_toggle_field(field: ToggleField, thread: &crate::db::Thread) -> bool {
    match field {
        ToggleField::Star => thread.is_starred,
        ToggleField::Read => thread.is_read,
        ToggleField::Pin => thread.is_pinned,
        ToggleField::Mute => thread.is_muted,
    }
}

fn write_toggle_field(field: ToggleField, thread: &mut crate::db::Thread, value: bool) {
    match field {
        ToggleField::Star => thread.is_starred = value,
        ToggleField::Read => thread.is_read = value,
        ToggleField::Pin => thread.is_pinned = value,
        ToggleField::Mute => thread.is_muted = value,
    }
}

fn toggle_to_operation(field: ToggleField, to: bool) -> MailOperation {
    match field {
        ToggleField::Star => MailOperation::SetStarred { to },
        ToggleField::Read => MailOperation::SetRead { to },
        ToggleField::Pin => MailOperation::SetPinned { to },
        ToggleField::Mute => MailOperation::SetMuted { to },
    }
}

fn toggle_to_mutation(
    field: ToggleField,
    account_id: String,
    thread_id: String,
    previous: bool,
) -> OptimisticMutation {
    match field {
        ToggleField::Star => OptimisticMutation::SetStarred {
            account_id,
            thread_id,
            previous,
        },
        ToggleField::Read => OptimisticMutation::SetRead {
            account_id,
            thread_id,
            previous,
        },
        ToggleField::Pin => OptimisticMutation::SetPinned {
            account_id,
            thread_id,
            previous,
        },
        ToggleField::Mute => OptimisticMutation::SetMuted {
            account_id,
            thread_id,
            previous,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use types::{SidebarSelection, SystemFolder, VirtualView};

    fn trash_from(selection: SidebarSelection) -> MailOperation {
        match resolve_intent(MailActionIntent::Trash, &UiContext { selection }) {
            ResolveOutcome::Resolved(resolved) => resolved.operation,
            _ => panic!("a trash resolves to one operation"),
        }
    }

    #[test]
    fn a_conversation_deleted_from_a_folder_leaves_that_folder_only() {
        let from = |source: &str| MailOperation::MoveToFolder {
            dest: FolderId::from("TRASH"),
            source: Some(FolderId::from(source)),
        };
        assert_eq!(trash_from(SidebarSelection::Inbox), from("INBOX"));
        assert_eq!(
            trash_from(SidebarSelection::Folder(SystemFolder::Sent)),
            from("SENT")
        );
        assert_eq!(
            trash_from(SidebarSelection::ProviderFolder(FolderId::from("g-devis"))),
            from("g-devis")
        );
        // It still reads as a deletion, and its undo as one.
        let behavior = completion_behavior(&from("INBOX"));
        assert_eq!(behavior.success_key, "main.action.moved_to_trash");
    }

    #[test]
    fn a_conversation_deleted_from_no_folder_goes_whole() {
        // A view that is no folder, the trash itself, and the outbox of
        // every account, which is a view and no row of `folders`.
        for selection in [
            SidebarSelection::VirtualView(VirtualView::Starred),
            SidebarSelection::Folder(SystemFolder::Trash),
            SidebarSelection::ProviderFolder(FolderId::from(types::outbox::OUTBOX_VIEW_ID)),
        ] {
            assert_eq!(trash_from(selection), MailOperation::Trash);
        }
    }

    #[test]
    fn a_split_plan_redoes_only_its_own_accounts_threads() {
        let replay = Replay::Fresh(RedoAction {
            intent: MailActionIntent::Archive,
            threads: vec![
                ("a".to_owned(), "t1".to_owned()),
                ("b".to_owned(), "t2".to_owned()),
                ("a".to_owned(), "t3".to_owned()),
            ],
            messages: MessageTargets::from([
                (("a".to_owned(), "t1".to_owned()), vec!["m1".to_owned()]),
                (("b".to_owned(), "t2".to_owned()), vec!["m2".to_owned()]),
            ]),
        });
        let Replay::Fresh(limited) = replay.for_account("a") else {
            panic!("a fresh replay stays fresh");
        };
        assert_eq!(
            limited.threads,
            vec![
                ("a".to_owned(), "t1".to_owned()),
                ("a".to_owned(), "t3".to_owned())
            ]
        );
        assert_eq!(
            limited.messages,
            MessageTargets::from([(("a".to_owned(), "t1".to_owned()), vec!["m1".to_owned()])])
        );
        assert!(matches!(Replay::None.for_account("a"), Replay::None));
    }

    #[test]
    fn undoing_a_move_takes_back_what_the_move_took() {
        let plan = ActionExecutionPlan {
            operations: vec![(
                "acc".to_owned(),
                "t1".to_owned(),
                MailOperation::MoveToFolder {
                    dest: FolderId::from("TRASH"),
                    source: Some(FolderId::from("INBOX")),
                },
            )],
            behavior: completion_behavior(&MailOperation::Trash),
            compensation: CompensationContext::None,
            optimistic: Vec::new(),
            hidden: HiddenThreads::default(),
            replay: Replay::None,
            messages: MessageTargets::new(),
        };
        let outcomes = [service_api::actions::ActionOutcome::Success];
        let payloads = build_undo_payloads(&plan, &outcomes);
        assert!(matches!(
            payloads.as_slice(),
            [MailUndoPayload::MoveToFolder { source, moved_to, .. }]
                if source.as_str() == "INBOX" && moved_to.as_str() == "TRASH"
        ));
    }
}
