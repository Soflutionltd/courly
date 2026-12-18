use crate::app::ReadyApp;
use crate::message::Message;
use crate::ui::side_panel::daily::{Event, Note, Page, Status, message};
use iced::Task;
use service_api::RedactedString;
use std::io::Write;
use std::path::Path;

fn note_key(account: &str, thread: &str) -> String {
    let mut digest = blake3::Hasher::new();
    digest
        .update(&account.len().to_le_bytes())
        .update(account.as_bytes())
        .update(thread.as_bytes());
    digest.finalize().to_hex().to_string()
}

fn write_note(directory: &Path, key: &str, ciphertext: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(ciphertext.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(directory.join(key))?;
    Ok(())
}

impl ReadyApp {
    pub(super) fn handle_daily(&mut self, event: Event) -> Task<Message> {
        let state = &mut self.side_panel.my_day.daily;
        match event {
            Event::Items(generation, items) => {
                if generation == state.generation {
                    state.commitments = Some(items);
                }
            }
            Event::Back => {
                state.page = None;
                state.confirm = None;
                state.selected = None;
                state.notes.retain(|_, note| {
                    matches!(
                        note.status,
                        Status::Edited | Status::Saving | Status::WriteFailed
                    )
                });
            }
            Event::All => return self.open_commitments(),
            Event::Reply(account, thread) => return self.open_thread_of(account, thread),
            Event::News => {
                state.page = Some(Page::News);
                state.confirm = None;
                state.news_loading = true;
                return self.load_subscriptions();
            }
            Event::Confirm(id) => state.confirm = id,
            Event::Leave(id) => {
                if state.confirm.take().as_ref() == Some(&id)
                    && self.settings.subscriptions.iter().any(|item| {
                        item.account_id == id.0
                            && item.message_id == id.1
                            && self.sidebar.focus.allows(&item.account_id)
                    })
                {
                    return self.update(Message::Settings(
                        crate::ui::settings::SettingsMessage::LeaveList(id.0, id.1),
                    ));
                }
            }
            Event::Note => {
                let Some((account, thread, subject)) = self
                    .reading_pane
                    .note_target()
                    .filter(|(account, _, _)| self.sidebar.focus.allows(account))
                else {
                    state.no_thread = true;
                    return Task::none();
                };
                state.no_thread = false;
                state.page = Some(Page::Note);
                let key = note_key(&account, &thread);
                state.selected = Some(key.clone());
                let load = if state
                    .notes
                    .get(&key)
                    .is_some_and(|note| note.status != Status::ReadFailed)
                {
                    Task::none()
                } else {
                    state.notes.insert(
                        key.clone(),
                        Note {
                            subject,
                            body: RedactedString::new(""),
                            status: Status::Loading,
                        },
                    );
                    let service = self.service_client.clone();
                    let path = crate::APP_DATA_DIR
                        .get()
                        .map(|directory| directory.join("private-notes").join(&key));
                    Task::perform(
                        async move {
                            let ciphertext = match tokio::fs::read_to_string(path.ok_or(())?).await
                            {
                                Ok(value) => value,
                                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                                    return Ok(RedactedString::new(""));
                                }
                                Err(_) => return Err(()),
                            };
                            service
                                .ok_or(())?
                                .decrypt_for_storage(ciphertext)
                                .await
                                .map_err(|_| ())
                        },
                        move |body| message(Event::Loaded(key.clone(), body)),
                    )
                };
                self.side_panel.workspace = None;
                if self.window.extensions.calendar {
                    self.side_panel.module = crate::ui::side_panel::Module::MyDay;
                }
                return Task::batch([load, self.set_side_panel(true)]);
            }
            Event::Loaded(key, body) => {
                if let Some(note) = state.notes.get_mut(&key)
                    && note.status == Status::Loading
                {
                    match body {
                        Ok(text) => {
                            note.body = text;
                            note.status = Status::Ready;
                        }
                        Err(()) => note.status = Status::ReadFailed,
                    }
                }
            }
            Event::Edit(key, value) => {
                if let Some(note) = state.notes.get_mut(&key)
                    && matches!(
                        note.status,
                        Status::Ready | Status::Edited | Status::Saved | Status::WriteFailed
                    )
                {
                    note.body = value;
                    note.status = Status::Edited;
                }
            }
            Event::Save(key) => {
                let Some(note) = state
                    .notes
                    .get_mut(&key)
                    .filter(|note| matches!(note.status, Status::Edited | Status::WriteFailed))
                else {
                    return Task::none();
                };
                note.status = Status::Saving;
                let service = self.service_client.clone();
                let body = note.body.clone();
                let destination = key.clone();
                return Task::perform(
                    async move {
                        let directory = crate::APP_DATA_DIR.get().ok_or(())?.join("private-notes");
                        let ciphertext = service
                            .ok_or(())?
                            .encrypt_for_storage(body)
                            .await
                            .map_err(|_| ())?;
                        tokio::task::spawn_blocking(move || {
                            write_note(&directory, &destination, &ciphertext)
                        })
                        .await
                        .map_err(|_| ())?
                        .map_err(|_| ())
                    },
                    move |outcome| message(Event::Saved(key.clone(), outcome.is_ok())),
                );
            }
            Event::Saved(key, success) => {
                if let Some(note) = state.notes.get_mut(&key) {
                    note.status = if success {
                        Status::Saved
                    } else {
                        Status::WriteFailed
                    };
                }
                if !success {
                    self.status_bar
                        .show_confirmation(rust_i18n::t!("daily.error").into_owned());
                }
            }
        }
        Task::none()
    }
}

#[test]
fn notes_are_scoped_by_account_and_thread_and_replaced_atomically() {
    let path = tempfile::tempdir().expect("local test fixture");
    let key = note_key("ab", "c");
    assert_ne!(key, note_key("a", "bc"));
    assert_ne!(key, note_key("other", "c"));
    write_note(path.path(), &key, "ciphertext1").expect("local test fixture");
    write_note(path.path(), &key, "ciphertext2").expect("local test fixture");
    assert_eq!(
        std::fs::read_to_string(path.path().join(&key)).expect("local test fixture"),
        "ciphertext2"
    );
    assert_eq!(
        path.path().read_dir().expect("local test fixture").count(),
        1
    );
}
