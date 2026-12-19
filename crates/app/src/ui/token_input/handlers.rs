use iced::Rectangle;
use iced::advanced::Shell;
use iced::advanced::clipboard;
use iced::keyboard;
use iced::mouse;

use super::layout::{selected_index, text_area_origin};
use super::render::measure_text_width;
use super::types::TokenInputMessage;
use super::widget::{TokenInputState, TokenInputWidget};

/// Byte offset of the caret in the text being typed. The app owns that text
/// and can replace it at any time (a bubble turned back into text, an
/// address validated into a bubble), so a caret remembered for a text of
/// another length falls back to the end.
pub(super) fn caret_offset(state: &TokenInputState, text: &str) -> usize {
    match state.caret {
        Some((offset, length)) if length == text.len() && text.is_char_boundary(offset) => offset,
        _ => text.len(),
    }
}

fn previous_boundary(text: &str, offset: usize) -> usize {
    text[..offset]
        .char_indices()
        .next_back()
        .map_or(0, |(index, _)| index)
}

fn next_boundary(text: &str, offset: usize) -> usize {
    text[offset..]
        .chars()
        .next()
        .map_or(offset, |character| offset + character.len_utf8())
}

/// The caret position nearest to `x`, measured from the start of the text.
fn caret_at(text: &str, x: f32) -> usize {
    let mut nearest = (f32::INFINITY, 0);
    let mut offset = 0;
    loop {
        let distance = (measure_text_width(&text[..offset]) - x).abs();
        if distance < nearest.0 {
            nearest = (distance, offset);
        }
        if offset == text.len() {
            return nearest.1;
        }
        offset = next_boundary(text, offset);
    }
}

/// Publish the text with `replacement` in place of `range`, and leave the
/// caret after it.
fn replace_text<M: Clone>(
    widget: &mut TokenInputWidget<'_, M>,
    state: &mut TokenInputState,
    range: std::ops::Range<usize>,
    replacement: &str,
    shell: &mut Shell<'_, M>,
) {
    let range = if state.all_text_selected {
        0..widget.text.len()
    } else {
        range
    };
    state.all_text_selected = false;
    let text = widget.text.to_mut();
    let caret = range.start + replacement.len();
    text.replace_range(range, replacement);
    state.caret = Some((caret, text.len()));
    shell.publish((widget.on_message)(TokenInputMessage::TextChanged(
        text.clone(),
    )));
}

pub(super) fn handle_left_click<M: Clone>(
    widget: &mut TokenInputWidget<'_, M>,
    state: &mut TokenInputState,
    cursor: mouse::Cursor,
    bounds: Rectangle,
    shell: &mut Shell<'_, M>,
) {
    if let Some(pos) = cursor.position_over(bounds) {
        state.all_text_selected = false;
        state.reset_blink();
        shell.request_redraw();
        // Hit-test tokens
        for (i, token) in widget.tokens.iter().enumerate() {
            if let Some(chip) = state.token_bounds.get(i) {
                let abs = Rectangle {
                    x: bounds.x + chip.x,
                    y: bounds.y + chip.y,
                    width: chip.width,
                    height: chip.height,
                };
                if abs.contains(pos) {
                    if !state.is_focused {
                        state.is_focused = true;
                        shell.publish((widget.on_message)(TokenInputMessage::Focused));
                    }
                    let click = iced::advanced::mouse::Click::new(
                        pos,
                        mouse::Button::Left,
                        state.last_click,
                    );
                    state.last_click = Some(click);
                    // One click selects the bubble; a second one on it turns
                    // it back into text to edit.
                    let message = if click.kind() == iced::advanced::mouse::click::Kind::Double {
                        state.drag_tracking = None;
                        widget.selected_token = None;
                        TokenInputMessage::EditToken(token.id)
                    } else {
                        widget.selected_token = Some(token.id);
                        TokenInputMessage::SelectToken(token.id)
                    };
                    shell.publish((widget.on_message)(message));
                    shell.capture_event();
                    return;
                }
            }
        }

        // Clicked in field, not on token - focus, and put the caret where
        // the click landed in the text being typed.
        if !state.is_focused {
            state.is_focused = true;
            shell.publish((widget.on_message)(TokenInputMessage::Focused));
        }
        widget.selected_token = None;
        state.last_click = None;
        let (text_x, _) = text_area_origin(&state.token_bounds, bounds.width, state.chip_v_offset);
        let caret = caret_at(&widget.text, pos.x - bounds.x - text_x);
        state.caret = Some((caret, widget.text.len()));
        shell.publish((widget.on_message)(TokenInputMessage::DeselectTokens));
        shell.capture_event();
        return;
    }

    // Clicked outside - blur
    if state.is_focused {
        state.blur();
        shell.publish((widget.on_message)(TokenInputMessage::Blurred));
    }
}

pub(super) fn handle_key_press<M: Clone>(
    widget: &mut TokenInputWidget<'_, M>,
    state: &mut TokenInputState,
    key: &keyboard::Key,
    modifiers: &keyboard::Modifiers,
    text: Option<&str>,
    shell: &mut Shell<'_, M>,
) {
    match key {
        // Paste: Ctrl+V / Cmd+V. Clipboard reads are asynchronous: request the
        // contents and mark the pending paste. The `Paste` message is emitted
        // from `update` once the runtime delivers the `clipboard::Event::Read`.
        keyboard::Key::Character(c)
            if (c.as_str() == "v" || c.as_str() == "V") && modifiers.command() =>
        {
            shell.read_clipboard(clipboard::Kind::Text);
            state.pending_paste = true;
            shell.capture_event();
        }

        keyboard::Key::Character(c) if modifiers.command() && c.eq_ignore_ascii_case("a") => {
            if !widget.text.is_empty() {
                state.all_text_selected = true;
                widget.selected_token = None;
                shell.publish((widget.on_message)(TokenInputMessage::DeselectTokens));
            } else if let [only] = widget.tokens {
                widget.selected_token = Some(only.id);
                shell.publish((widget.on_message)(TokenInputMessage::SelectToken(only.id)));
            }
            shell.capture_event();
        }

        // A group needs expansion by the compose layer. Editable text is
        // owned by this widget and has no inner text input to copy it.
        keyboard::Key::Character(c)
            if modifiers.command()
                && (c.eq_ignore_ascii_case("c") || c.eq_ignore_ascii_case("x")) =>
        {
            let cut = c.eq_ignore_ascii_case("x");
            if let Some(selected) = widget.selected_token {
                shell.publish((widget.on_message)(if cut {
                    TokenInputMessage::CutToken(selected)
                } else {
                    TokenInputMessage::CopyToken(selected)
                }));
            } else if state.all_text_selected && !widget.text.is_empty() {
                shell.write_clipboard(widget.text.to_string());
                if cut {
                    replace_text(widget, state, 0..widget.text.len(), "", shell);
                }
            }
            shell.capture_event();
        }

        keyboard::Key::Named(keyboard::key::Named::Delete | keyboard::key::Named::Backspace)
            if state.all_text_selected =>
        {
            replace_text(widget, state, 0..widget.text.len(), "", shell);
            shell.capture_event();
        }

        // Delete key: remove selected token. A focused field keeps the key
        // even with nothing to remove, so it never reaches the window-level
        // shortcut that deletes the conversation.
        keyboard::Key::Named(keyboard::key::Named::Delete) => {
            let caret = caret_offset(state, &widget.text);
            if let Some(selected) = widget.selected_token {
                shell.publish((widget.on_message)(TokenInputMessage::RemoveToken(
                    selected,
                )));
            } else if caret < widget.text.len() {
                let end = next_boundary(&widget.text, caret);
                replace_text(widget, state, caret..end, "", shell);
            }
            shell.capture_event();
        }

        // Backspace
        keyboard::Key::Named(keyboard::key::Named::Backspace) => {
            handle_backspace(widget, state, shell);
        }

        // Home / End: caret to the ends of the text being typed
        keyboard::Key::Named(keyboard::key::Named::Home) if !widget.text.is_empty() => {
            state.all_text_selected = false;
            state.caret = Some((0, widget.text.len()));
            shell.request_redraw();
            shell.capture_event();
        }
        keyboard::Key::Named(keyboard::key::Named::End) if !widget.text.is_empty() => {
            state.all_text_selected = false;
            state.caret = None;
            shell.request_redraw();
            shell.capture_event();
        }

        // Arrow Up/Down: autocomplete navigation when dropdown open
        keyboard::Key::Named(keyboard::key::Named::ArrowUp) if widget.autocomplete_open => {
            shell.publish((widget.on_message)(TokenInputMessage::AutocompleteUp));
            shell.capture_event();
        }
        keyboard::Key::Named(keyboard::key::Named::ArrowDown) if widget.autocomplete_open => {
            shell.publish((widget.on_message)(TokenInputMessage::AutocompleteDown));
            shell.capture_event();
        }

        // Left arrow: navigate to previous token
        keyboard::Key::Named(keyboard::key::Named::ArrowLeft) => {
            handle_arrow_left(widget, state, shell);
        }

        // Right arrow: navigate to next token or text
        keyboard::Key::Named(keyboard::key::Named::ArrowRight) => {
            handle_arrow_right(widget, state, shell);
        }

        // Escape: dismiss autocomplete if open, otherwise blur
        keyboard::Key::Named(keyboard::key::Named::Escape) => {
            if widget.autocomplete_open {
                shell.publish((widget.on_message)(
                    TokenInputMessage::AutocompleteDismissKey,
                ));
            } else {
                state.blur();
                shell.publish((widget.on_message)(TokenInputMessage::Blurred));
            }
            shell.capture_event();
        }

        // Enter / Tab: accept autocomplete if open, otherwise tokenize
        keyboard::Key::Named(keyboard::key::Named::Enter | keyboard::key::Named::Tab) => {
            if widget.autocomplete_open {
                shell.publish((widget.on_message)(TokenInputMessage::AutocompleteAccept));
                shell.capture_event();
            } else if !widget.text.is_empty() {
                let text = widget.text.to_string();
                shell.publish((widget.on_message)(TokenInputMessage::TokenizeText(text)));
                shell.capture_event();
            }
        }

        // Comma / Semicolon: always tokenize. Judged on the character typed,
        // not the key: on a French Mac layout Shift turns the ";" key into
        // "." and the "," key into "?".
        keyboard::Key::Character(c)
            if !modifiers.command() && is_separator(text.unwrap_or(c.as_str())) =>
        {
            if !widget.text.is_empty() {
                let text = widget.text.to_string();
                shell.publish((widget.on_message)(TokenInputMessage::TokenizeText(text)));
            }
            shell.capture_event();
        }

        // Space: tokenize if looks like email, else append
        keyboard::Key::Named(keyboard::key::Named::Space) if !modifiers.command() => {
            handle_space(widget, state, shell);
        }

        // Regular character input. Prefer the `text` field from the
        // KeyPressed event (post-modifier, post-IME) over `Key::Character`,
        // which only carries the unmodified logical key. Otherwise typing
        // e.g. Shift+2 on a non-US layout inserts "2" instead of "@".
        _ if !modifiers.command() => {
            let typed = text.or_else(|| match key {
                keyboard::Key::Character(c) => Some(c.as_str()),
                _ => None,
            });
            if let Some(typed) = typed {
                insert_text(widget, state, typed, shell);
            }
        }

        _ => {}
    }
}

pub(super) fn insert_text<M: Clone>(
    widget: &mut TokenInputWidget<'_, M>,
    state: &mut TokenInputState,
    typed: &str,
    shell: &mut Shell<'_, M>,
) {
    if typed.is_empty() || typed.chars().any(char::is_control) {
        return;
    }
    widget.selected_token = None;
    let caret = caret_offset(state, &widget.text);
    replace_text(widget, state, caret..caret, typed, shell);
    shell.capture_event();
}

/// Whether the character typed ends an address.
fn is_separator(typed: &str) -> bool {
    matches!(typed, "," | ";")
}

fn handle_backspace<M: Clone>(
    widget: &mut TokenInputWidget<'_, M>,
    state: &mut TokenInputState,
    shell: &mut Shell<'_, M>,
) {
    if let Some(selected) = widget.selected_token.take() {
        shell.publish((widget.on_message)(TokenInputMessage::RemoveToken(
            selected,
        )));
        shell.capture_event();
        return;
    }
    if widget.text.is_empty() {
        if !widget.tokens.is_empty() {
            shell.publish((widget.on_message)(TokenInputMessage::BackspaceAtStart));
        }
        shell.capture_event();
    } else {
        let caret = caret_offset(state, &widget.text);
        if caret > 0 {
            let start = previous_boundary(&widget.text, caret);
            replace_text(widget, state, start..caret, "", shell);
        }
        shell.capture_event();
    }
}

/// Move the caret one character inside the text being typed. False when no
/// text is being typed, a bubble is selected, or the caret is already at
/// that end, so the arrow goes on to the bubbles.
fn move_caret<M: Clone>(
    widget: &TokenInputWidget<'_, M>,
    state: &mut TokenInputState,
    forward: bool,
    shell: &mut Shell<'_, M>,
) -> bool {
    if widget.text.is_empty() || widget.selected_token.is_some() {
        return false;
    }
    if state.all_text_selected {
        state.all_text_selected = false;
        state.caret = (!forward).then_some((0, widget.text.len()));
        shell.capture_event();
        return true;
    }
    let caret = caret_offset(state, &widget.text);
    let moved = if forward {
        next_boundary(&widget.text, caret)
    } else {
        previous_boundary(&widget.text, caret)
    };
    if moved == caret {
        return false;
    }
    state.caret = Some((moved, widget.text.len()));
    shell.request_redraw();
    shell.capture_event();
    true
}

fn handle_arrow_left<M: Clone>(
    widget: &TokenInputWidget<'_, M>,
    state: &mut TokenInputState,
    shell: &mut Shell<'_, M>,
) {
    if move_caret(widget, state, false, shell) || widget.tokens.is_empty() {
        return;
    }

    match selected_index(widget.tokens, widget.selected_token) {
        Some(idx) if idx > 0 => {
            // Move selection to previous token
            shell.publish((widget.on_message)(TokenInputMessage::ArrowSelectToken(
                widget.tokens[idx - 1].id,
            )));
            shell.capture_event();
        }
        Some(_) => {
            // Already at first token, do nothing
            shell.capture_event();
        }
        None => {
            // The caret is at the start of the text: select the last token
            if let Some(last) = widget.tokens.last() {
                shell.publish((widget.on_message)(TokenInputMessage::ArrowSelectToken(
                    last.id,
                )));
                shell.capture_event();
            }
        }
    }
}

fn handle_arrow_right<M: Clone>(
    widget: &TokenInputWidget<'_, M>,
    state: &mut TokenInputState,
    shell: &mut Shell<'_, M>,
) {
    if move_caret(widget, state, true, shell) || widget.tokens.is_empty() {
        return;
    }

    if let Some(idx) = selected_index(widget.tokens, widget.selected_token) {
        if idx + 1 < widget.tokens.len() {
            // Move selection to next token
            shell.publish((widget.on_message)(TokenInputMessage::ArrowSelectToken(
                widget.tokens[idx + 1].id,
            )));
        } else {
            // At last token: deselect and focus text
            shell.publish((widget.on_message)(TokenInputMessage::ArrowToText));
        }
        shell.capture_event();
    }
}

fn handle_space<M: Clone>(
    widget: &mut TokenInputWidget<'_, M>,
    state: &mut TokenInputState,
    shell: &mut Shell<'_, M>,
) {
    if !widget.text.is_empty() && widget.text.contains('@') {
        let text = widget.text.to_string();
        shell.publish((widget.on_message)(TokenInputMessage::TokenizeText(text)));
    } else if !widget.text.is_empty() {
        let caret = caret_offset(state, &widget.text);
        replace_text(widget, state, caret..caret, " ", shell);
    }
    shell.capture_event();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_typed_comma_or_semicolon_ends_an_address() {
        assert!(is_separator(","));
        assert!(is_separator(";"));
        // Shift on the French Mac ";" and "," keys.
        assert!(!is_separator("."));
        assert!(!is_separator("?"));
    }

    fn state_with_caret(offset: usize, length: usize) -> TokenInputState {
        TokenInputState {
            caret: Some((offset, length)),
            ..TokenInputState::default()
        }
    }

    #[test]
    fn the_caret_sits_at_the_end_until_it_is_moved() {
        assert_eq!(
            caret_offset(&TokenInputState::default(), "bob@example.com"),
            15
        );
    }

    #[test]
    fn a_moved_caret_is_kept_while_the_text_keeps_its_length() {
        assert_eq!(caret_offset(&state_with_caret(3, 15), "bob@example.com"), 3);
    }

    #[test]
    fn a_caret_set_for_another_text_falls_back_to_the_end() {
        // The app replaced the text, for instance with a bubble being edited.
        assert_eq!(
            caret_offset(&state_with_caret(3, 15), "alice@example.com"),
            17
        );
    }

    #[test]
    fn the_caret_steps_over_whole_characters() {
        let text = "zoé@example.com";
        assert_eq!(next_boundary(text, 2), 4);
        assert_eq!(previous_boundary(text, 4), 2);
        assert_eq!(previous_boundary(text, 0), 0);
        assert_eq!(next_boundary(text, text.len()), text.len());
    }
}
