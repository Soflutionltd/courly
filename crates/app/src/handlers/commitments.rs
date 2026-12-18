//! Commitments: writing one down from a mail, and storing it.

use iced::Task;
use rust_i18n::t;

use crate::app::ReadyApp;
use crate::message::Message;
use crate::ui::commitment_dialog::{
    CommitmentDialog, CommitmentDialogMessage, CommitmentDraft, Direction, TEXT_INPUT_ID,
};
use crate::ui::commitment_list::{
    CLOSED_SHOWN_FOR, CommitmentList, CommitmentListMessage, CommitmentsLoaded, TO_ANSWER_LIMIT,
    TO_ANSWER_WINDOW,
};
use rtsk::db::queries_extra::ReplyNeededRow;
use rtsk::db::types::DbCommitment;

/// The request that stores `item` as it is, open or closed as `done` says.
fn save_params_of(item: &DbCommitment, done: bool) -> service_api::CommitmentSaveParams {
    service_api::CommitmentSaveParams {
        id: item.id.clone(),
        account_id: item.account_id.clone(),
        direction: item.direction.clone(),
        text: item.text.clone(),
        person_name: item.person_name.clone(),
        person_address: item.person_address.clone(),
        due_date: item.due_date.clone(),
        thread_id: item.thread_id.clone(),
        message_id: item.message_id.clone(),
        done,
    }
}

/// The request that records the answer owed to `mail` as dealt with: a
/// closed commitment, so the mail stops waiting and shows among what was
/// done lately.
fn answered_params_of(mail: &ReplyNeededRow) -> service_api::CommitmentSaveParams {
    let subject = mail.subject.as_deref().map(str::trim).unwrap_or_default();
    let text = if subject.is_empty() {
        t!("main.commitment.answer").into_owned()
    } else {
        t!("main.commitment.answer_about", subject = subject).into_owned()
    };
    service_api::CommitmentSaveParams {
        id: uuid::Uuid::new_v4().to_string(),
        account_id: mail.account_id.clone(),
        direction: Direction::Owed.as_stored().to_owned(),
        text,
        person_name: mail
            .from_name
            .clone()
            .filter(|name| !name.trim().is_empty()),
        person_address: Some(mail.from_address.clone()),
        due_date: None,
        thread_id: Some(mail.thread_id.clone()),
        message_id: Some(mail.message_id.clone()),
        done: true,
    }
}

/// The name and the address of the first person in an address header
/// ("Name <a@b>, c@d"). The address is what later tells whose answer came:
/// without it, a message from anyone else in the conversation would count.
fn first_recipient(raw: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(raw) = raw else {
        return (None, None);
    };
    // Where the first separator outside a quoted name is, and where the
    // first address in angle brackets opens.
    let mut quoted = false;
    let mut separator = None;
    let mut bracket = None;
    for (at, c) in raw.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ',' | ';' if !quoted && separator.is_none() => separator = Some(at),
            '<' if !quoted => {
                bracket = Some(at);
                break;
            }
            _ => {}
        }
    }
    // A name is often written with a comma and no quotes ("Doe, Jane
    // <jane@example.org>"): what stands before the bracket is all one name,
    // unless its first piece is already an address of its own.
    let bare_first = separator.is_some_and(|at| raw[..at].contains('@'));
    let end = match (bracket, separator) {
        (Some(open), _) if !bare_first => raw[open..]
            .find('>')
            .map_or(raw.len(), |close| open + close + 1),
        (_, Some(at)) => at,
        (_, None) => raw.len(),
    };
    let entry = raw[..end].trim();
    let (name, address) = match entry.rsplit_once('<') {
        Some((name, rest)) => (
            name.trim().trim_matches('"').trim(),
            rest.trim_end_matches('>').trim(),
        ),
        None => ("", entry),
    };
    let address = address.contains('@').then(|| address.to_owned());
    let name = (!name.is_empty() && Some(name) != address.as_deref()).then(|| name.to_owned());
    // An entry that is a bare name still names the person.
    let name = name.or_else(|| (address.is_none() && !entry.is_empty()).then(|| entry.to_owned()));
    (name, address)
}

impl ReadyApp {
    /// Open the dialog on the sentence the reader selected in the message
    /// at `message_index` of the open conversation.
    pub(crate) fn note_commitment(
        &mut self,
        message_index: usize,
        text: &str,
        direction: Direction,
    ) -> Task<Message> {
        let Some(message) = self
            .reading_pane
            .thread_messages
            .get(message_index)
            .cloned()
        else {
            return Task::none();
        };
        self.note_commitment_on(&message, text, direction)
    }

    /// Open the dialog on `text`, a commitment drawn from `message`. A
    /// message rebuilt from a quote the mailbox no longer holds has no id:
    /// the commitment then points at no message.
    pub(crate) fn note_commitment_on(
        &mut self,
        message: &crate::db::ThreadMessage,
        text: &str,
        direction: Direction,
    ) -> Task<Message> {
        // The other person: whoever wrote the mail, or the first one it
        // was written to when the reader wrote it.
        let (person_name, person_address) = if message.is_own_message {
            first_recipient(message.to_addresses.as_deref())
        } else {
            (
                message
                    .from_name
                    .clone()
                    .filter(|name| !name.trim().is_empty()),
                message.from_address.clone(),
            )
        };
        let draft = CommitmentDraft {
            id: None,
            account_id: message.account_id.clone(),
            direction,
            // A selection runs over line ends; a commitment is one line.
            text: text.split_whitespace().collect::<Vec<_>>().join(" "),
            person_name,
            person_address,
            due_date: None,
            thread_id: Some(message.thread_id.clone()).filter(|id| !id.is_empty()),
            message_id: Some(message.id.clone()).filter(|id| !id.is_empty()),
            done: false,
        };
        self.commitment_dialog = Some(CommitmentDialog::new(draft, jiff::Zoned::now().date()));
        iced::widget::operation::focus(TEXT_INPUT_ID)
    }

    pub(crate) fn handle_commitment_dialog(
        &mut self,
        msg: CommitmentDialogMessage,
    ) -> Task<Message> {
        let Some(dialog) = self.commitment_dialog.as_mut() else {
            return Task::none();
        };
        match msg {
            CommitmentDialogMessage::TextChanged(text) => dialog.set_text(text),
            CommitmentDialogMessage::DirectionPicked(direction) => dialog.set_direction(direction),
            CommitmentDialogMessage::DuePicked(due) => dialog.set_due(due),
            CommitmentDialogMessage::DateTyped(typed) => dialog.type_date(typed),
            CommitmentDialogMessage::Cancel => {
                if !dialog.pending {
                    self.commitment_dialog = None;
                }
            }
            CommitmentDialogMessage::Submit => {
                if !dialog.can_submit() {
                    return Task::none();
                }
                let Some(client) = self.service_client.clone() else {
                    dialog.error = Some(t!("main.commitment.service_not_connected").into_owned());
                    return Task::none();
                };
                dialog.pending = true;
                dialog.error = None;
                let params = dialog.save_params();
                return Task::perform(
                    async move {
                        client
                            .save_commitment(params)
                            .await
                            .map_err(|error| error.to_string())
                    },
                    |result| Message::CommitmentDialog(CommitmentDialogMessage::Done(result)),
                );
            }
            CommitmentDialogMessage::Done(Err(error)) => {
                dialog.pending = false;
                dialog.error = Some(error);
            }
            CommitmentDialogMessage::Done(Ok(())) => {
                self.commitment_dialog = None;
                self.status_bar
                    .show_confirmation(t!("main.commitment.saved").into_owned());
                return self.refresh_commitments();
            }
        }
        Task::none()
    }

    pub(crate) fn open_commitments(&mut self) -> Task<Message> {
        self.commitment_list = Some(CommitmentList::new(jiff::Zoned::now().date()));
        self.load_commitments()
    }

    fn refresh_commitments(&mut self) -> Task<Message> {
        let list = if self.commitment_list.is_some() {
            self.load_commitments()
        } else {
            Task::none()
        };
        Task::batch([list, self.reload_daily_items()])
    }

    fn load_commitments(&self) -> Task<Message> {
        self.fetch_commitments()
            .map(|result| Message::CommitmentList(CommitmentListMessage::Loaded(result)))
    }

    pub(crate) fn fetch_commitments(&self) -> Task<Result<CommitmentsLoaded, String>> {
        let focus = self.sidebar.focus.clone();
        let db = std::sync::Arc::clone(&self.db);
        let now = jiff::Timestamp::now().as_second();
        let closed_since = now - CLOSED_SHOWN_FOR;
        let to_answer_since_ms = (now - TO_ANSWER_WINDOW) * 1000;
        Task::perform(
            async move {
                db.with_read(move |conn| {
                    Ok(CommitmentsLoaded {
                        items: rtsk::db::queries_extra::list_commitments(conn, closed_since)?,
                        replies: rtsk::db::queries_extra::commitment_replies(conn)?
                            .into_iter()
                            .collect(),
                        to_answer: rtsk::db::queries_extra::threads_awaiting_reply(
                            conn,
                            to_answer_since_ms,
                            TO_ANSWER_LIMIT,
                        )?,
                    })
                })
                .await
            },
            move |result| {
                result.map(|mut loaded| {
                    loaded.items.retain(|entry| focus.allows(&entry.account_id));
                    loaded
                        .to_answer
                        .retain(|entry| focus.allows(&entry.account_id));
                    loaded
                })
            },
        )
    }

    pub(crate) fn handle_commitment_list(&mut self, msg: CommitmentListMessage) -> Task<Message> {
        let Some(list) = self.commitment_list.as_mut() else {
            return Task::none();
        };
        match msg {
            CommitmentListMessage::Loaded(Ok(loaded)) => list.set_loaded(loaded),
            CommitmentListMessage::OpenToAnswer(message_id) => {
                let Some((account_id, thread_id)) = list
                    .find_to_answer(&message_id)
                    .map(|mail| (mail.account_id.clone(), mail.thread_id.clone()))
                else {
                    return Task::none();
                };
                self.commitment_list = None;
                return self.open_thread_of(account_id, thread_id);
            }
            CommitmentListMessage::Answered(message_id) => {
                let Some(params) = list.find_to_answer(&message_id).map(answered_params_of) else {
                    return Task::none();
                };
                let Some(client) = self.service_client.clone() else {
                    list.error = Some(t!("main.commitment.service_not_connected").into_owned());
                    return Task::none();
                };
                return Task::perform(
                    async move {
                        client
                            .save_commitment(params)
                            .await
                            .map_err(|error| error.to_string())
                    },
                    |result| Message::CommitmentList(CommitmentListMessage::Written(result)),
                );
            }
            CommitmentListMessage::Loaded(Err(error))
            | CommitmentListMessage::Written(Err(error)) => list.error = Some(error),
            CommitmentListMessage::Written(Ok(())) => return self.refresh_commitments(),
            CommitmentListMessage::Close => self.commitment_list = None,
            CommitmentListMessage::SetDone(id, done) => {
                let Some(params) = list.find(&id).map(|item| save_params_of(item, done)) else {
                    return Task::none();
                };
                let Some(client) = self.service_client.clone() else {
                    list.error = Some(t!("main.commitment.service_not_connected").into_owned());
                    return Task::none();
                };
                return Task::perform(
                    async move {
                        client
                            .save_commitment(params)
                            .await
                            .map_err(|error| error.to_string())
                    },
                    |result| Message::CommitmentList(CommitmentListMessage::Written(result)),
                );
            }
            CommitmentListMessage::Delete(id) => {
                let Some(client) = self.service_client.clone() else {
                    list.error = Some(t!("main.commitment.service_not_connected").into_owned());
                    return Task::none();
                };
                return Task::perform(
                    async move {
                        client
                            .delete_commitment(id)
                            .await
                            .map_err(|error| error.to_string())
                    },
                    |result| Message::CommitmentList(CommitmentListMessage::Written(result)),
                );
            }
            CommitmentListMessage::Edit(id) => {
                let Some(item) = list.find(&id) else {
                    return Task::none();
                };
                let Some(direction) = Direction::from_stored(&item.direction) else {
                    return Task::none();
                };
                let draft = CommitmentDraft {
                    id: Some(item.id.clone()),
                    account_id: item.account_id.clone(),
                    direction,
                    text: item.text.clone(),
                    person_name: item.person_name.clone(),
                    person_address: item.person_address.clone(),
                    due_date: item.due_date.as_deref().and_then(|day| day.parse().ok()),
                    thread_id: item.thread_id.clone(),
                    message_id: item.message_id.clone(),
                    done: item.done_at.is_some(),
                };
                self.commitment_dialog =
                    Some(CommitmentDialog::new(draft, jiff::Zoned::now().date()));
                return iced::widget::operation::focus(TEXT_INPUT_ID);
            }
            CommitmentListMessage::OpenMail(id) => {
                let Some((account_id, thread_id)) = list
                    .find(&id)
                    .and_then(|item| Some((item.account_id.clone(), item.thread_id.clone()?)))
                else {
                    return Task::none();
                };
                self.commitment_list = None;
                return self.open_thread_of(account_id, thread_id);
            }
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::first_recipient;

    fn person(name: Option<&str>, address: Option<&str>) -> (Option<String>, Option<String>) {
        (name.map(str::to_owned), address.map(str::to_owned))
    }

    #[test]
    fn the_first_recipient_gives_its_name_and_its_address() {
        assert_eq!(
            first_recipient(Some("Ada Lovelace <ada@example.org>, bob@example.net")),
            person(Some("Ada Lovelace"), Some("ada@example.org"))
        );
        assert_eq!(
            first_recipient(Some(
                "\"Lovelace, Ada\" <ada@example.org>; Bob <bob@example.net>"
            )),
            person(Some("Lovelace, Ada"), Some("ada@example.org"))
        );
        assert_eq!(
            first_recipient(Some("ada@example.org, bob@example.net")),
            person(None, Some("ada@example.org"))
        );
        assert_eq!(
            first_recipient(Some("<ada@example.org>")),
            person(None, Some("ada@example.org"))
        );
    }

    #[test]
    fn a_name_with_an_unquoted_comma_keeps_its_address() {
        assert_eq!(
            first_recipient(Some("Lovelace, Ada <ada@example.org>, bob@example.net")),
            person(Some("Lovelace, Ada"), Some("ada@example.org"))
        );
        // A bare address first is an entry of its own.
        assert_eq!(
            first_recipient(Some("ada@example.org, Bob <bob@example.net>")),
            person(None, Some("ada@example.org"))
        );
        assert_eq!(
            first_recipient(Some("ada@example.org; Lovelace, Ada <other@example.org>")),
            person(None, Some("ada@example.org"))
        );
    }

    #[test]
    fn a_header_without_an_address_names_the_person_at_most() {
        assert_eq!(first_recipient(Some("Ada")), person(Some("Ada"), None));
        assert_eq!(first_recipient(Some("  ")), person(None, None));
        assert_eq!(first_recipient(None), person(None, None));
    }
}
