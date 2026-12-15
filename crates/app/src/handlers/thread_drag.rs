//! Dragging messages from the list onto a sidebar folder.

use std::collections::VecDeque;

use iced::{Point, Task};
use rtsk::scope::ViewScope;
use rust_i18n::t;
use service_api::actions::FolderId;
use service_api::{MessageCopyOutcome, MessageCopyToAccountParams};

use crate::action_resolve::{MailActionIntent, MessageTargets};
use crate::app::ReadyApp;
use crate::message::Message;
use crate::ui::sidebar::DropFolder;
use crate::ui::thread_list::{HiddenThread, HiddenThreads, ThreadListMessage};

/// Movement below this many pixels is a click, not a drag.
const DRAG_THRESHOLD: f32 = 4.0;

/// A thread, by account id and thread id: indices shift when sync
/// reloads the list mid-drag.
type ThreadKey = (String, String);

/// A left press on a row, followed until release.
#[derive(Debug, Clone)]
pub(crate) struct ThreadDrag {
    pressed: ThreadKey,
    origin: Option<Point>,
    cursor: Option<Point>,
    /// The dragged messages, once the pointer has moved far enough.
    threads: Vec<ThreadKey>,
}

/// What follows the pointer while messages are dragged.
pub(crate) struct DragGhost<'a> {
    pub count: usize,
    /// (account id, thread id) of the row the drag started on.
    pub pressed: (&'a str, &'a str),
    pub cursor: Point,
}

impl ThreadDrag {
    pub(crate) fn ghost(&self) -> Option<DragGhost<'_>> {
        if self.threads.is_empty() {
            return None;
        }
        Some(DragGhost {
            count: self.threads.len(),
            pressed: (&self.pressed.0, &self.pressed.1),
            cursor: self.cursor?,
        })
    }
}

/// One row moving to another account: a whole conversation, or the one
/// message the row stands for when the list shows a row per message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CopyJob {
    account_id: String,
    thread_id: String,
    message_id: Option<String>,
}

/// Conversations on their way to another account. Each is copied to the
/// destination first; the originals go to their Trash only once copied, so
/// a failure on the way never loses a message.
pub(crate) struct CrossAccountMove {
    target_account_id: String,
    /// The folder row the conversations were dropped on.
    destination: DropFolder,
    pending: VecDeque<CopyJob>,
    /// The one being copied now.
    current: Option<CopyJob>,
    copied: Vec<CopyJob>,
    total: usize,
    /// The rows taken out of the list at the drop, put back if their copy
    /// does not happen.
    hidden: HiddenThreads,
}

/// The conversations of a move into a Microsoft mailbox that has not let
/// Courly in over IMAP yet, waiting for its sign-in to grant that.
pub(crate) struct ParkedCrossAccountMove {
    target_account_id: String,
    destination: DropFolder,
    threads: Vec<ThreadKey>,
}

#[derive(Debug, Clone, Copy)]
pub enum ThreadDragMessage {
    Moved(Point),
    Released,
    Cancel,
}

impl ReadyApp {
    pub(crate) fn start_thread_drag(&mut self, index: usize) {
        self.thread_drag = self
            .thread_list
            .threads
            .get(index)
            .filter(|thread| !thread.is_local_draft)
            .map(|thread| ThreadDrag {
                pressed: (thread.account_id.clone(), thread.id.clone()),
                origin: None,
                cursor: None,
                threads: Vec::new(),
            });
    }

    pub(crate) fn handle_thread_drag(&mut self, message: ThreadDragMessage) -> Task<Message> {
        match message {
            ThreadDragMessage::Moved(position) => {
                let Some(drag) = self.thread_drag.as_mut() else {
                    return Task::none();
                };
                drag.cursor = Some(position);
                let origin = *drag.origin.get_or_insert(position);
                if drag.threads.is_empty() && origin.distance(position) > DRAG_THRESHOLD {
                    self.begin_thread_drag();
                }
                Task::none()
            }
            ThreadDragMessage::Released => self.drop_threads(),
            ThreadDragMessage::Cancel => {
                self.end_thread_drag();
                Task::none()
            }
        }
    }

    /// The selection moves when the pressed row is part of it; any other
    /// row moves alone, as in Outlook.
    pub(crate) fn begin_thread_drag(&mut self) {
        let selected = self.selected_thread_keys();
        let Some(drag) = self.thread_drag.as_mut().filter(|d| d.threads.is_empty()) else {
            return;
        };
        drag.threads = if selected.contains(&drag.pressed) {
            selected
        } else {
            vec![drag.pressed.clone()]
        };
        let mut accounts: Vec<String> = drag.threads.iter().map(|(a, _)| a.clone()).collect();
        accounts.sort_unstable();
        accounts.dedup();
        self.thread_list.cancel_press();
        self.sidebar.start_message_drop(accounts);
    }

    fn end_thread_drag(&mut self) -> Option<(ThreadDrag, Option<DropFolder>)> {
        let drag = self.thread_drag.take()?;
        let target = self
            .sidebar
            .message_drop
            .take()
            .and_then(|drop| drop.target);
        Some((drag, target))
    }

    fn drop_threads(&mut self) -> Task<Message> {
        let Some((drag, Some(target))) = self.end_thread_drag() else {
            return Task::none();
        };
        if drag.threads.is_empty() {
            return Task::none();
        }
        if let ViewScope::Account(target_account) = &target.scope
            && drag
                .threads
                .iter()
                .all(|(account, _)| account != target_account)
        {
            return self.start_cross_account_move(&drag.threads, target_account.clone(), target);
        }
        // Dropping on the folder already shown moves nothing. The folder is
        // the same only in the same account: Inbox of another account is
        // another folder.
        if self.sidebar.selected_folder().is_some_and(|folder| {
            folder.folder_id == target.folder_id && self.sidebar.selected_scope == target.scope
        }) {
            return Task::none();
        }
        // The move acts on the selection: a row dragged from outside it
        // becomes the selection first.
        let select = if drag.threads == self.selected_thread_keys() {
            Task::none()
        } else {
            let Some(index) = self
                .thread_list
                .threads
                .iter()
                .position(|t| t.account_id == drag.pressed.0 && t.id == drag.pressed.1)
            else {
                return Task::none();
            };
            self.handle_thread_list(ThreadListMessage::SelectThread(index))
        };
        let action = self.update(Message::EmailAction(MailActionIntent::move_to(
            FolderId::from(target.folder_id),
        )));
        Task::batch([select, action])
    }

    /// Copy the dragged rows to `target` of another account, one
    /// conversation at a time, after taking them out of the list.
    fn start_cross_account_move(
        &mut self,
        threads: &[ThreadKey],
        target_account_id: String,
        target: DropFolder,
    ) -> Task<Message> {
        if self.cross_account_move.is_some() {
            self.status_bar
                .show_confirmation(t!("main.cross_move.busy").into_owned());
            return Task::none();
        }
        let jobs = copy_jobs(threads, &self.thread_list.threads);
        if jobs.is_empty() {
            return Task::none();
        }
        let messages = message_targets(&jobs);
        let hidden = self.thread_list.hide_rows(threads, &messages);
        self.cross_account_move = Some(CrossAccountMove {
            target_account_id,
            destination: target,
            total: jobs.len(),
            pending: jobs.into(),
            current: None,
            copied: Vec::new(),
            hidden,
        });
        self.copy_next_conversation()
    }

    fn copy_next_conversation(&mut self) -> Task<Message> {
        let Some(moving) = self.cross_account_move.as_mut() else {
            return Task::none();
        };
        let Some(job) = moving.pending.pop_front() else {
            return self.finish_cross_account_move(None);
        };
        let done = moving.copied.len() + 1;
        let total = moving.total;
        let params = MessageCopyToAccountParams {
            source_account_id: job.account_id.clone(),
            thread_id: job.thread_id.clone(),
            message_id: job.message_id.clone(),
            target_account_id: moving.target_account_id.clone(),
            target_folder_id: moving.destination.folder_id.clone(),
        };
        moving.current = Some(job);
        self.status_bar.show_confirmation(
            t!(
                "main.cross_move.progress",
                done = done.to_string(),
                total = total.to_string()
            )
            .into_owned(),
        );
        let Some(client) = self.service_client.clone() else {
            return self
                .finish_cross_account_move(Some(t!("main.cross_move.offline").into_owned()));
        };
        Task::perform(
            async move {
                client
                    .message_copy_to_account(params)
                    .await
                    .map(|ack| ack.outcome)
                    .map_err(|error| error.to_string())
            },
            Message::CrossAccountCopied,
        )
    }

    pub(crate) fn handle_cross_account_copied(
        &mut self,
        result: Result<MessageCopyOutcome, String>,
    ) -> Task<Message> {
        let Some(moving) = self.cross_account_move.as_mut() else {
            return Task::none();
        };
        match result {
            Ok(MessageCopyOutcome::Copied) => {
                if let Some(job) = moving.current.take() {
                    moving.copied.push(job);
                }
                self.copy_next_conversation()
            }
            Ok(MessageCopyOutcome::NeedsMailboxAccess) => {
                let mut threads: Vec<ThreadKey> = Vec::new();
                for job in moving.current.iter().chain(&moving.pending) {
                    let key = (job.account_id.clone(), job.thread_id.clone());
                    if !threads.contains(&key) {
                        threads.push(key);
                    }
                }
                let target_account_id = moving.target_account_id.clone();
                self.parked_cross_account_move = Some(ParkedCrossAccountMove {
                    target_account_id: target_account_id.clone(),
                    destination: moving.destination.clone(),
                    threads,
                });
                let finished = self.finish_cross_account_move(Some(
                    t!("main.cross_move.needs_access").into_owned(),
                ));
                // The destination's Microsoft sign-in asks for IMAP access;
                // the move picks up again once it completes.
                Task::batch([
                    finished,
                    self.handle_open_reauth_wizard(target_account_id, true),
                ])
            }
            Err(error) => {
                log::warn!("[cross-account move] copy failed: {error}");
                self.finish_cross_account_move(Some(
                    t!("main.cross_move.failed", error = error).into_owned(),
                ))
            }
        }
    }

    /// The copied conversations leave their account for its Trash; the rows
    /// of the others come back. `stopped` says why the move ended early.
    fn finish_cross_account_move(&mut self, stopped: Option<String>) -> Task<Message> {
        let Some(moving) = self.cross_account_move.take() else {
            return Task::none();
        };
        self.thread_list
            .restore_threads(left_behind(&moving.hidden, &moving.copied));
        let completed = stopped.is_none();
        let message = stopped.unwrap_or_else(|| {
            t!(
                "main.cross_move.done",
                count = moving.copied.len().to_string()
            )
            .into_owned()
        });
        self.status_bar.show_confirmation(message);
        if moving.copied.is_empty() {
            return Task::none();
        }
        let mut keys: Vec<ThreadKey> = Vec::new();
        for job in &moving.copied {
            let key = (job.account_id.clone(), job.thread_id.clone());
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        let messages = message_targets(&moving.copied);
        let trash = self.run_email_action(MailActionIntent::Trash, &keys, &messages, false);
        // Every conversation went: show them where they were dropped, which
        // also puts that folder on the fast sync cadence so they show soon.
        let open = if completed {
            self.sidebar
                .open_drop_folder(&moving.destination)
                .map_or_else(Task::none, |event| self.handle_sidebar_event(event))
        } else {
            Task::none()
        };
        Task::batch([trash, open])
    }

    /// The destination's sign-in completed: a move parked for want of its
    /// IMAP access starts again. Another account's sign-in leaves it parked.
    pub(crate) fn resume_parked_cross_account_move(&mut self, account_id: &str) -> Task<Message> {
        let Some(parked) = self
            .parked_cross_account_move
            .take_if(|parked| parked.target_account_id == account_id)
        else {
            return Task::none();
        };
        self.start_cross_account_move(
            &parked.threads,
            parked.target_account_id,
            parked.destination,
        )
    }

    fn selected_thread_keys(&self) -> Vec<ThreadKey> {
        self.thread_list
            .selected_indices()
            .into_iter()
            .filter_map(|index| self.thread_list.threads.get(index))
            .map(|thread| (thread.account_id.clone(), thread.id.clone()))
            .collect()
    }
}

/// One copy per row dragged: the row's message alone when the list shows a
/// row per message, else its whole conversation.
fn copy_jobs(threads: &[ThreadKey], rows: &[crate::db::Thread]) -> Vec<CopyJob> {
    let mut jobs = Vec::new();
    for (account_id, thread_id) in threads {
        let mut found = false;
        for row in rows
            .iter()
            .filter(|row| &row.account_id == account_id && &row.id == thread_id)
        {
            found = true;
            let job = CopyJob {
                account_id: account_id.clone(),
                thread_id: thread_id.clone(),
                message_id: row.message_id.clone(),
            };
            if !jobs.contains(&job) {
                jobs.push(job);
            }
        }
        if !found {
            jobs.push(CopyJob {
                account_id: account_id.clone(),
                thread_id: thread_id.clone(),
                message_id: None,
            });
        }
    }
    jobs
}

/// The hidden rows whose copy did not happen: they go back in the list,
/// and their messages stay where they are.
fn left_behind<'a>(hidden: &'a HiddenThreads, copied: &[CopyJob]) -> Vec<&'a HiddenThread> {
    hidden
        .threads
        .iter()
        .filter(|hidden| {
            !copied.iter().any(|job| {
                job.account_id == hidden.thread.account_id
                    && job.thread_id == hidden.thread.id
                    && (job.message_id.is_none() || job.message_id == hidden.thread.message_id)
            })
        })
        .collect()
}

/// The messages singled out among `jobs`, as the action pipeline takes
/// them: a conversation copied whole is absent and acted on whole.
fn message_targets(jobs: &[CopyJob]) -> MessageTargets {
    let mut targets = MessageTargets::new();
    for job in jobs {
        if let Some(message_id) = &job.message_id {
            targets
                .entry((job.account_id.clone(), job.thread_id.clone()))
                .or_default()
                .push(message_id.clone());
        }
    }
    targets
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(thread_id: &str, message_id: Option<&str>) -> crate::db::Thread {
        crate::db::Thread {
            id: thread_id.to_string(),
            account_id: "src".to_string(),
            subject: None,
            snippet: None,
            last_message_at: None,
            message_count: 1,
            is_read: true,
            is_starred: false,
            is_replied: false,
            is_forwarded: false,
            is_undelivered: false,
            is_pinned: false,
            is_muted: false,
            is_flag_complete: false,
            has_attachments: false,
            label_paints: Vec::new(),
            from_name: None,
            from_address: None,
            to_addresses: None,
            is_local_draft: false,
            match_kind: None,
            also_matched: Vec::new(),
            folder_name: None,
            message_id: message_id.map(str::to_string),
            match_message_id: None,
        }
    }

    fn job(thread_id: &str, message_id: Option<&str>) -> CopyJob {
        CopyJob {
            account_id: "src".to_string(),
            thread_id: thread_id.to_string(),
            message_id: message_id.map(str::to_string),
        }
    }

    #[test]
    fn a_conversation_whose_copy_failed_stays_and_is_not_trashed() {
        let rows = [row("t1", None), row("t2", None), row("t3", Some("m1"))];
        let hidden = HiddenThreads {
            threads: rows
                .iter()
                .enumerate()
                .map(|(index, thread)| HiddenThread {
                    index,
                    thread: thread.clone(),
                })
                .collect(),
            held_selection: false,
        };
        let jobs = copy_jobs(
            &[
                ("src".to_string(), "t1".to_string()),
                ("src".to_string(), "t2".to_string()),
                ("src".to_string(), "t3".to_string()),
            ],
            &rows,
        );
        assert_eq!(
            jobs,
            [job("t1", None), job("t2", None), job("t3", Some("m1"))]
        );

        // t1 was copied, then the copy of t2 failed: t3 was never tried.
        let copied = [job("t1", None)];
        let back: Vec<&str> = left_behind(&hidden, &copied)
            .iter()
            .map(|hidden| hidden.thread.id.as_str())
            .collect();
        assert_eq!(back, ["t2", "t3"]);
        // Only what was copied goes to the source Trash.
        assert!(message_targets(&copied).is_empty());
        assert_eq!(
            message_targets(&[job("t3", Some("m1"))])
                .get(&("src".to_string(), "t3".to_string()))
                .map(Vec::as_slice),
            Some(&["m1".to_string()][..])
        );
    }
}
