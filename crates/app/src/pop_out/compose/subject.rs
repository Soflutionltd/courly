//! A single-line subject. Keep Iced's editor and key bindings, but draw the
//! spelling dots from the very same glyph runs as the text, including scroll.
use super::{ComposeMessage, ComposeState, proofread::SPELLING_COLOR};
use crate::{
    Message,
    pop_out::PopOutMessage,
    ui::{
        layout::{PAD_INPUT, TEXT_TITLE},
        theme,
    },
};
use iced::advanced::{
    Layout, Renderer as _, Shell, Widget, clipboard,
    graphics::text::Editor,
    layout, renderer, shell,
    text::{self, Editor as _, Renderer as _, editor},
    widget::{self, Operation, Tree},
};
use iced::{Element, Event, Length, Rectangle, Renderer, Size, Theme, mouse, window};
use std::ops::Range;

pub(super) fn field(id: window::Id, compose: &ComposeState) -> Element<'_, Message> {
    Element::new(Subject {
        id,
        value: &compose.subject,
        marks: &compose.proofread.subject_marks,
    })
}

struct Subject<'a> {
    id: window::Id,
    value: &'a str,
    marks: &'a [Range<usize>],
}

struct State {
    editor: Editor,
    focus: editor::State,
    value: String,
    transaction: Option<shell::Tracking>,
}

impl Default for State {
    fn default() -> Self {
        // A bare Iced editor has no lines. Even a blank subject needs line zero for hit testing.
        Self {
            editor: Editor::with_text(""),
            focus: editor::State::default(),
            value: String::new(),
            transaction: None,
        }
    }
}

impl State {
    fn apply(&mut self, update: editor::Update<Message>, shell: &mut Shell<'_, Message>) -> bool {
        use editor::{Action, Edit, Motion, Update};
        match update {
            Update::Action(action) => {
                let action = match action {
                    Action::Edit(Edit::Enter) | Action::Move(Motion::Up | Motion::Down) => {
                        return false;
                    }
                    Action::Edit(Edit::Paste(s)) => {
                        Action::Edit(Edit::Paste(std::sync::Arc::new(s.lines().collect())))
                    }
                    Action::MiddleClick(_) => {
                        shell.read_clipboard_primary(clipboard::Kind::Text);
                        action
                    }
                    other => other,
                };
                let changed = action.is_edit();
                self.editor.perform(action);
                shell.capture_event();
                shell.request_redraw();
                return changed;
            }
            Update::Focus | Update::InputMethod => {
                shell.request_redraw();
                shell.capture_event();
            }
            Update::Unfocus => shell.request_redraw(),
            Update::Release => {}
            Update::Copy(s) => {
                shell.write_clipboard(s);
                shell.capture_event();
            }
            Update::CopyPrimary(s) => {
                shell.write_clipboard_primary(s);
                shell.capture_event();
            }
            Update::Paste => {
                shell.read_clipboard(clipboard::Kind::Text);
                shell.capture_event();
            }
            Update::RedrawAt(at) => shell.request_redraw_at(at),
            Update::Custom(msg) => {
                shell.publish(msg);
                shell.capture_event();
            }
            Update::Sequence(updates) => {
                let mut changed = false;
                for u in updates {
                    changed |= self.apply(u, shell);
                }
                return changed;
            }
        }
        false
    }
}

impl Widget<Message, Theme, Renderer> for Subject<'_> {
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<State>()
    }
    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(State::default())
    }
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fit)
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) {
        let state = tree.state.downcast_mut::<State>();
        if state.value != self.value
            && state
                .transaction
                .as_ref()
                .is_none_or(shell::Tracking::is_processed)
        {
            state.editor.overwrite(self.value);
            self.value.clone_into(&mut state.value);
        }
        let limits = limits
            .width(Length::Fill)
            .height(Length::Fit)
            .shrink(PAD_INPUT);
        state.editor.update(
            limits.bounds(),
            renderer.font(),
            TEXT_TITLE.into(),
            renderer.line_height(),
            text::Wrapping::None,
            text::Alignment::Default,
            renderer.hint_factor(),
            &mut text::parser::PlainText,
        );
        tree.size = limits
            .resolve(Length::Fill, Length::Fit, state.editor.min_bounds())
            .expand(PAD_INPUT);
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout,
        _: &Rectangle,
        _: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_mut::<State>();
        operation.text_input(None, layout.bounds(), &mut state.editor);
        operation.focusable(None, layout.bounds(), &mut state.focus);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        _: &Renderer,
        shell: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        if let Some(update) = state.focus.update(
            &state.editor,
            event,
            layout.bounds(),
            PAD_INPUT,
            cursor,
            editor::Binding::from_key_press,
        ) && state.apply(update, shell)
        {
            state.value = state.editor.text();
            state.transaction = Some(shell.publish_and_track(Message::PopOut(
                self.id,
                PopOutMessage::Compose(ComposeMessage::SubjectChanged(state.value.clone())),
            )));
        }
        if matches!(event, Event::Window(window::Event::RedrawRequested(_))) {
            shell.request_input_method(
                &state
                    .focus
                    .input_method(&state.editor, layout.bounds().shrink(PAD_INPUT).position()),
            );
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _: &renderer::Style,
        layout: Layout,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds().shrink(PAD_INPUT);
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let style =
            theme::TextInputClass::Inline.style()(theme, iced::widget::text_input::Status::Active);
        state.focus.draw(
            &state.editor,
            renderer,
            bounds.position(),
            clip,
            editor::Style {
                value: style.value,
                selection: style.selection,
            },
        );
        if self.marks.is_empty() || state.value != self.value {
            return;
        }
        renderer.with_layer(clip, |renderer| {
            for span in marked_spans(&state.editor, self.value, self.marks) {
                let mut x = bounds.x + span.start;
                while x < bounds.x + span.end {
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: Rectangle {
                                x,
                                y: bounds.y + bounds.height - 2.0,
                                width: 2.0,
                                height: 2.0,
                            },
                            ..Default::default()
                        },
                        SPELLING_COLOR,
                    );
                    x += 3.5;
                }
            }
        });
    }

    fn mouse_interaction(
        &self,
        _: &Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        _: &Rectangle,
        _: &Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::default()
        }
    }
}

// Proofreading ranges count characters, while glyphs point to UTF-8 bytes.
fn marked_spans(editor: &Editor, value: &str, marks: &[Range<usize>]) -> Vec<Range<f32>> {
    let factor = editor.hint_factor().unwrap_or(1.0);
    let buffer = editor.buffer();
    let scroll = buffer.scroll().horizontal;
    let offsets: Vec<_> = value
        .char_indices()
        .map(|(i, _)| i)
        .chain([value.len()])
        .collect();
    let Some(run) = buffer.layout_runs().next() else {
        return vec![];
    };
    marks
        .iter()
        .filter_map(|mark| {
            let start = *offsets.get(mark.start)?;
            let end = *offsets.get(mark.end)?;
            let mut left = f32::INFINITY;
            let mut right = f32::NEG_INFINITY;
            for g in run.glyphs.iter().filter(|g| g.start < end && g.end > start) {
                left = left.min(g.x);
                right = right.max(g.x + g.w);
            }
            (right > left).then_some((left - scroll) / factor..(right - scroll) / factor)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_subject_accepts_click_before_first_keystroke() {
        let mut state = State::default();
        state.editor.update(
            Size::new(320., 25.),
            iced::Font::default(),
            TEXT_TITLE.into(),
            text::LineHeight::default(),
            text::Wrapping::None,
            text::Alignment::Default,
            None,
            &mut text::parser::PlainText,
        );
        assert_eq!(state.editor.line_count(), 1);
        for _ in 0..2 {
            state.editor.perform(editor::Action::Click(
                iced::Point::new(86., 10.),
                iced::advanced::mouse::click::Kind::Single,
            ));
            state
                .editor
                .perform(editor::Action::Edit(editor::Edit::Insert('É')));
            assert_eq!(state.editor.text(), "É");
            state
                .editor
                .perform(editor::Action::Edit(editor::Edit::Backspace));
            assert_eq!(state.editor.text(), "");
            assert_eq!(state.editor.line_count(), 1);
        }
    }

    #[test]
    fn marks_start_after_accents_and_match_the_shaped_text() {
        let text = "Été Intert pour une œuvre";
        let mut editor = Editor::with_text(text);
        editor.update(
            Size::new(320., 25.),
            iced::Font::default(),
            TEXT_TITLE.into(),
            text::LineHeight::default(),
            text::Wrapping::None,
            text::Alignment::Default,
            None,
            &mut text::parser::PlainText,
        );
        let spans = marked_spans(&editor, text, &[0..3, 4..10]);
        assert_eq!(spans.len(), 2);
        assert!(spans[1].start > spans[0].end);
        assert!(spans[1].end > spans[1].start);
    }
}
