//! Spelling and grammar in compose windows: a check once typing pauses,
//! the fixes made as one types, the menu of the text and the dictionary.

use std::time::Duration;

use iced::Task;
use rte::Action as RteAction;

use crate::pop_out::compose::proofread::{self as proofreading, BodyMenu};
use crate::pop_out::compose::{ComposeMessage, ComposeState};
use crate::pop_out::{PopOutMessage, PopOutWindow};
use crate::{Message, ReadyApp};

fn compose_message(window_id: iced::window::Id, msg: ComposeMessage) -> Message {
    Message::PopOut(window_id, PopOutMessage::Compose(msg))
}

/// How a message changes the text being written, for the check after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TextChange {
    Unchanged,
    /// Typed, pasted or cut: a mistake just typed may be fixed by itself.
    Typed,
    /// Undone: fixes made by themselves just before are turned down.
    Undone,
    /// Changed otherwise: redone, a suggestion or an emoji put in.
    Changed,
    /// The text is first focused: what a draft holds is checked at once.
    FirstFocus,
}

/// How `msg` changes the text of the compose `state`.
pub(super) fn text_change(state: &ComposeState, msg: &ComposeMessage) -> TextChange {
    match msg {
        ComposeMessage::BodyChanged(RteAction::Edit(_) | RteAction::Paste(_) | RteAction::Cut) => {
            TextChange::Typed
        }
        ComposeMessage::BodyChanged(RteAction::Focus) if state.proofread.generation == 0 => {
            TextChange::FirstFocus
        }
        ComposeMessage::SubjectChanged(_) | ComposeMessage::BodyPasteHtml(_) => TextChange::Changed,
        ComposeMessage::BodyChanged(RteAction::Undo) => TextChange::Undone,
        ComposeMessage::BodyChanged(RteAction::Redo)
        | ComposeMessage::EmojiPickerSelected(_)
        | ComposeMessage::LinkInsert
        | ComposeMessage::TranslationDone { .. } => TextChange::Changed,
        _ => TextChange::Unchanged,
    }
}

/// Whether `msg` belongs to spelling and grammar.
pub(super) fn is_proofreading(msg: &ComposeMessage) -> bool {
    matches!(
        msg,
        ComposeMessage::ProofreadTick(_)
            | ComposeMessage::ProofreadDone { .. }
            | ComposeMessage::BodyRightPress(_)
            | ComposeMessage::DismissBodyMenu
            | ComposeMessage::ProofreadReplace(_)
            | ComposeMessage::ProofreadIgnore
            | ComposeMessage::ProofreadLearn
            | ComposeMessage::BodyCut
            | ComposeMessage::BodyCopy
            | ComposeMessage::BodyPaste
    )
}

impl ReadyApp {
    fn compose_state_mut(&mut self, window_id: iced::window::Id) -> Option<&mut ComposeState> {
        match self.pop_out_windows.get_mut(&window_id) {
            Some(PopOutWindow::Compose(state)) => Some(state),
            _ => None,
        }
    }

    /// After the text of a compose window changed: fix the word a space
    /// just ended when that cannot be wrong, redraw the marks from what is
    /// known, and check the text once a word ends or typing pauses.
    pub(super) fn after_text_change(
        &mut self,
        window_id: iced::window::Id,
        change: TextChange,
    ) -> Task<Message> {
        if change == TextChange::Unchanged {
            return Task::none();
        }
        let enabled = self.settings.proofread_enabled;
        let autocorrect = self.settings.proofread_autocorrect;
        let known = &self.settings.proofread_dictionary;
        let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&window_id) else {
            return Task::none();
        };
        let proofread = &mut state.proofread;
        proofread.menu = None;
        if !enabled {
            proofread.reset();
            return Task::none();
        }
        proofread.after_edit(change == TextChange::Undone);
        proofread.generation += 1;
        proofread.typed_at = (change == TextChange::Typed).then_some(state.body.selection.focus);
        let word_ended = proofread.word_just_ended(&state.body);
        if autocorrect && word_ended && proofread.fix_word_just_typed(&mut state.body, known) {
            state.draft_dirty = true;
        }
        proofread.refresh_marks(&state.body, &state.subject, known);
        // A word just ended is checked at once, for its verb or agreement to
        // be fixed before the next one is typed.
        let delay = if change == TextChange::FirstFocus || word_ended {
            Duration::ZERO
        } else {
            proofreading::CHECK_DELAY
        };
        let generation = proofread.generation;
        Task::perform(tokio::time::sleep(delay), move |()| {
            compose_message(window_id, ComposeMessage::ProofreadTick(generation))
        })
    }

    /// Handle a spelling and grammar message of a compose window.
    pub(super) fn handle_compose_proofread(
        &mut self,
        window_id: iced::window::Id,
        msg: ComposeMessage,
    ) -> Task<Message> {
        match msg {
            ComposeMessage::ProofreadTick(generation) => self.start_check(window_id, generation),
            ComposeMessage::ProofreadDone { generation, result } => {
                let autocorrect = self.settings.proofread_autocorrect;
                let known = &self.settings.proofread_dictionary;
                let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&window_id)
                else {
                    return Task::none();
                };
                if let Err(error) = &result.checker {
                    log::warn!("proofreading unavailable: {error}");
                    state.proofread.unavailable = true;
                    state.proofread.reset();
                    return Task::none();
                }
                state
                    .proofread
                    .take_result(result, &state.body, &state.subject);
                state
                    .proofread
                    .refresh_marks(&state.body, &state.subject, known);
                let fixed = generation == state.proofread.generation
                    && autocorrect
                    && state.proofread.autocorrect(&mut state.body);
                if !fixed {
                    return Task::none();
                }
                state.draft_dirty = true;
                // The fixed paragraph is new text: it is checked in turn.
                state.proofread.generation += 1;
                state
                    .proofread
                    .refresh_marks(&state.body, &state.subject, known);
                self.start_check(window_id, generation + 1)
            }
            ComposeMessage::BodyRightPress(offset) => {
                let known = &self.settings.proofread_dictionary;
                let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&window_id)
                else {
                    return Task::none();
                };
                let issue = state.proofread.issue_at_caret(&state.body, known);
                state.context_menu = None;
                state.proofread.menu = Some(BodyMenu { offset, issue });
                Task::none()
            }
            ComposeMessage::DismissBodyMenu => {
                if let Some(state) = self.compose_state_mut(window_id) {
                    state.proofread.menu = None;
                }
                Task::none()
            }
            ComposeMessage::ProofreadReplace(replacement) => {
                let Some(state) = self.compose_state_mut(window_id) else {
                    return Task::none();
                };
                let Some(marked) = state.proofread.menu.take().and_then(|menu| menu.issue) else {
                    return Task::none();
                };
                if !state
                    .body
                    .replace_range(marked.block_index, marked.issue.range, &replacement)
                {
                    return Task::none();
                }
                state.draft_dirty = true;
                self.after_text_change(window_id, TextChange::Changed)
            }
            ComposeMessage::ProofreadIgnore => {
                let known = &self.settings.proofread_dictionary;
                let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&window_id)
                else {
                    return Task::none();
                };
                if let Some(marked) = state.proofread.menu.take().and_then(|menu| menu.issue) {
                    state.proofread.ignore(marked.word);
                    state
                        .proofread
                        .refresh_marks(&state.body, &state.subject, known);
                }
                Task::none()
            }
            ComposeMessage::ProofreadLearn => {
                let Some(state) = self.compose_state_mut(window_id) else {
                    return Task::none();
                };
                let Some(marked) = state.proofread.menu.take().and_then(|menu| menu.issue) else {
                    return Task::none();
                };
                self.learn_word(&marked.word)
            }
            ComposeMessage::BodyCopy | ComposeMessage::BodyCut => {
                let cut = matches!(msg, ComposeMessage::BodyCut);
                let Some(state) = self.compose_state_mut(window_id) else {
                    return Task::none();
                };
                state.proofread.menu = None;
                let copied = state.body.selection_text();
                if copied.is_empty() {
                    return Task::none();
                }
                state
                    .body
                    .perform(if cut { RteAction::Cut } else { RteAction::Copy });
                let write = iced::clipboard::write(copied).discard();
                if !cut {
                    return write;
                }
                state.draft_dirty = true;
                Task::batch([write, self.after_text_change(window_id, TextChange::Typed)])
            }
            ComposeMessage::BodyPaste => {
                let Some(state) = self.compose_state_mut(window_id) else {
                    return Task::none();
                };
                state.proofread.menu = None;
                iced::clipboard::read_html().then(move |html| {
                    if let Ok(content) = html
                        && !content.trim().is_empty()
                    {
                        return Task::done(compose_message(
                            window_id,
                            ComposeMessage::BodyPasteHtml(content.as_ref().clone()),
                        ));
                    }
                    iced::clipboard::read_text().map(move |result| match result {
                        Ok(content) => compose_message(
                            window_id,
                            ComposeMessage::BodyChanged(RteAction::Paste(content.as_ref().clone())),
                        ),
                        Err(_) => compose_message(window_id, ComposeMessage::Noop),
                    })
                })
            }
            _ => Task::none(),
        }
    }

    /// Check the paragraphs not checked yet, unless the text changed since
    /// the edit numbered `generation`.
    fn start_check(&mut self, window_id: iced::window::Id, generation: u64) -> Task<Message> {
        let settings = &self.settings;
        let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&window_id) else {
            return Task::none();
        };
        let proofread = &mut state.proofread;
        if !settings.proofread_enabled
            || proofread.unavailable
            || generation != proofread.generation
        {
            return Task::none();
        }
        let language = proofreading::language_for(
            &settings.proofread_language,
            &state.body,
            proofread.language,
        );
        if proofread.language != Some(language) {
            proofread.reset();
            proofread.language = Some(language);
        }
        let unchecked = proofread.unchecked(&state.body, &state.subject);
        if unchecked.is_empty() {
            proofread.refresh_marks(&state.body, &state.subject, &settings.proofread_dictionary);
            return Task::none();
        }
        Task::perform(
            proofreading::check(
                language,
                proofread.checker.clone(),
                unchecked,
                settings.proofread_dictionary.clone(),
            ),
            move |result| {
                compose_message(
                    window_id,
                    ComposeMessage::ProofreadDone { generation, result },
                )
            },
        )
    }

    /// Add `word` to the dictionary, kept across launches, and take its
    /// marks away in every compose window.
    fn learn_word(&mut self, word: &str) -> Task<Message> {
        let word = word.trim().to_lowercase();
        if word.is_empty() || !self.settings.proofread_dictionary.insert(word) {
            return Task::none();
        }
        let known = &self.settings.proofread_dictionary;
        for window in self.pop_out_windows.values_mut() {
            if let PopOutWindow::Compose(state) = window {
                state
                    .proofread
                    .refresh_marks(&state.body, &state.subject, known);
            }
        }
        let mut words: Vec<&str> = known.iter().map(String::as_str).collect();
        words.sort_unstable();
        let value = service_api::SettingValue::ProofreadDictionary(words.join("\n"));
        let Some(client) = self.service_client.as_ref().cloned() else {
            log::warn!("settings.set: no ServiceClient yet; dictionary not persisted");
            return Task::none();
        };
        Task::perform(
            async move { client.set_settings(vec![value]).await },
            |result| {
                if let Err(e) = result {
                    log::warn!("settings.set proofread_dictionary failed: {e}");
                }
                Message::Noop
            },
        )
    }
}
