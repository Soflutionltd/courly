use std::borrow::Cow;

use iced::advanced::clipboard;
use iced::advanced::input_method::{self, InputMethod};
use iced::advanced::layout;
use iced::advanced::renderer::{self, Renderer as _};
use iced::advanced::text::Renderer as _;
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::{Layout, Shell, Widget};
use iced::keyboard;
use iced::mouse;
use iced::time::{Duration, Instant};
use iced::{Element, Event, Length, Point, Rectangle, Size, Theme, border};

use crate::font;
use crate::ui::layout::*;

use super::handlers::{handle_key_press, handle_left_click, insert_text};
use super::layout::{chip_display_label, estimate_token_width};
use super::render::{draw_group_icon, draw_text_area};
use super::types::{Token, TokenId, TokenInputMessage};

/// Transient widget state stored in iced's tree.
#[derive(Debug, Default)]
pub(super) struct TokenInputState {
    /// Cached per-token bounds from the last layout pass (relative to
    /// widget origin).
    pub(super) token_bounds: Vec<Rectangle>,
    /// Whether the widget is focused.
    pub(super) is_focused: bool,
    pub(super) all_text_selected: bool,
    pub(super) caret_hidden: bool,
    pub(super) next_blink: Option<Instant>,
    pub(super) preedit: Option<input_method::Preedit>,
    /// Where the caret sits in the text being typed, as `(byte offset,
    /// length of the text it was set for)`. `None` is the end of the text.
    /// See `handlers::caret_offset`.
    pub(super) caret: Option<(usize, usize)>,
    /// The token of this field being dragged, until the button is released,
    /// with where in the bubble it was grabbed.
    pub(super) dragging: Option<(TokenId, iced::Vector)>,
    /// Tracking a potential drag: (token_id, mouse_down_origin).
    pub(super) drag_tracking: Option<(TokenId, Point)>,
    /// Vertical offset applied to chips and the text area when the field
    /// is taller than the chips need (to match iced text_input's height
    /// for the same `TEXT_LG`). Computed in `layout()`.
    pub(super) chip_v_offset: f32,
    /// Set when a paste has requested a clipboard read that has not yet
    /// arrived. Clipboard reads are asynchronous; the runtime delivers the
    /// contents via a `clipboard::Event::Read`, at which point we emit
    /// `TokenInputMessage::Paste`.
    pub(super) pending_paste: bool,
    /// The last left click on a token, to tell a double click.
    pub(super) last_click: Option<iced::advanced::mouse::Click>,
}

impl TokenInputState {
    const BLINK: Duration = Duration::from_millis(500);

    pub(super) fn reset_blink(&mut self) {
        self.caret_hidden = false;
        self.next_blink = Some(Instant::now() + Self::BLINK);
    }

    pub(super) fn blur(&mut self) {
        self.is_focused = false;
        self.all_text_selected = false;
        self.pending_paste = false;
        self.preedit = None;
        self.next_blink = None;
        self.last_click = None;
    }
}

pub(super) struct TokenInputWidget<'a, M> {
    pub(super) tokens: &'a [Token],
    // Keep edits within an event batch until the next view is built.
    pub(super) text: Cow<'a, str>,
    pub(super) placeholder: String,
    pub(super) on_message: Box<dyn Fn(TokenInputMessage) -> M + 'a>,
    /// Which token the parent considers selected (for backspace flow).
    pub(super) selected_token: Option<TokenId>,
    /// Whether the autocomplete dropdown is currently visible.
    /// When true, ArrowUp/Down/Enter/Tab/Escape emit autocomplete messages
    /// instead of normal token navigation.
    pub(super) autocomplete_open: bool,
}

/// Creates a token input field element.
///
/// This is a custom `advanced::Widget` that renders token chips in a
/// wrapping flow layout followed by a text input area.
///
/// # Arguments
/// * `tokens` - current tokens (from the model)
/// * `text` - current input text (from the model)
/// * `placeholder` - placeholder text when empty
/// * `selected_token` - which token is selected (for backspace-delete flow)
/// * `on_message` - callback converting `TokenInputMessage` to the caller's
///   message type
pub fn token_input_field<'a, M: Clone + 'a>(
    tokens: &'a [Token],
    text: &'a str,
    placeholder: String,
    selected_token: Option<TokenId>,
    autocomplete_open: bool,
    on_message: impl Fn(TokenInputMessage) -> M + 'a,
) -> Element<'a, M> {
    TokenInputWidget {
        tokens,
        text: Cow::Borrowed(text),
        placeholder,
        on_message: Box::new(on_message),
        selected_token,
        autocomplete_open,
    }
    .into()
}

impl<M: Clone> Widget<M, Theme, iced::Renderer> for TokenInputWidget<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<TokenInputState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(TokenInputState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(&mut self, tree: &mut Tree, _renderer: &iced::Renderer, limits: &layout::Limits) {
        let state = tree.state.downcast_mut::<TokenInputState>();
        if self.text.is_empty() {
            state.all_text_selected = false;
        }
        let max_width = limits.bounds().width;
        let inner_width = max_width - PAD_TOKEN_INPUT.left - PAD_TOKEN_INPUT.right;

        let mut x: f32 = 0.0;
        let mut y: f32 = 0.0;
        state.token_bounds.clear();

        // Layout each token chip in a wrapping flow
        for token in self.tokens {
            let chip_width = estimate_token_width(token);
            if x + chip_width > inner_width && x > 0.0 {
                x = 0.0;
                y += TOKEN_HEIGHT + TOKEN_ROW_SPACING;
            }
            state.token_bounds.push(Rectangle {
                x: PAD_TOKEN_INPUT.left + x,
                y: PAD_TOKEN_INPUT.top + y,
                width: chip_width,
                height: TOKEN_HEIGHT,
            });
            x += chip_width + TOKEN_SPACING;
        }

        // Text input wraps to a new row if not enough space
        let remaining = inner_width - x;
        if remaining < TOKEN_TEXT_MIN_WIDTH && x > 0.0 {
            y += TOKEN_HEIGHT + TOKEN_ROW_SPACING;
        }

        let raw_chip_height = PAD_TOKEN_INPUT.top + y + TOKEN_HEIGHT + PAD_TOKEN_INPUT.bottom;

        // Match iced text_input(TEXT_LG, PAD_INPUT) for a single-row field
        // so To/Cc/Bcc and Subject end up the same height. iced's formula:
        //   padding.top + LineHeight::default().to_absolute(text_size) + padding.bottom
        // with default LineHeight = Relative(1.3).
        let single_row_height = PAD_INPUT.top + TEXT_LG * 1.3 + PAD_INPUT.bottom;
        let total_height = single_row_height.max(raw_chip_height);

        // If the field is taller than chips need (single-row case), shift
        // chip bounds and the text area down so they sit centered in the
        // taller slot.
        let chip_v_offset = ((total_height - raw_chip_height) / 2.0).max(0.0);
        if chip_v_offset > 0.0 {
            for bound in &mut state.token_bounds {
                bound.y += chip_v_offset;
            }
        }
        state.chip_v_offset = chip_v_offset;

        tree.size = Size::new(max_width, total_height);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<TokenInputState>();
        let bounds = layout.bounds();
        let palette = theme.palette();

        // The field has no box of its own: recipients sit directly on the
        // compose header, whose rows are separated by hairlines.

        // Draw each token chip
        for (i, token) in self.tokens.iter().enumerate() {
            let Some(chip_bounds) = state.token_bounds.get(i) else {
                continue;
            };
            let abs = Rectangle {
                x: bounds.x + chip_bounds.x,
                y: bounds.y + chip_bounds.y,
                width: chip_bounds.width,
                height: chip_bounds.height,
            };

            let is_selected = self.selected_token == Some(token.id);
            let is_hovered = cursor.position().is_some_and(|pos| abs.contains(pos));
            let is_dragged = state.dragging.is_some_and(|(id, _)| id == token.id);

            // A validated recipient reads as a grey bubble, apart from the
            // text still being typed after it. The bubble being dragged
            // fades where it was: the one under the pointer is the real one.
            let chip_bg = if is_selected {
                palette.primary.base.color
            } else if is_hovered {
                palette.background.weak.color
            } else {
                palette.background.weaker.color
            };
            let text_color = if is_selected {
                palette.primary.base.text
            } else {
                palette.background.base.text
            };
            let fade = if is_dragged { DRAG_SOURCE_ALPHA } else { 1.0 };
            draw_chip(
                renderer,
                token,
                abs,
                chip_bg.scale_alpha(fade),
                text_color.scale_alpha(fade),
            );

            // The dragged bubble follows the pointer, held where it was
            // grabbed, above everything else in the window.
            if let Some((_, grab)) = state.dragging.filter(|_| is_dragged)
                && let Some(pointer) = cursor.position()
            {
                let held = Rectangle {
                    x: pointer.x - grab.x,
                    y: pointer.y - grab.y,
                    ..abs
                };
                renderer.with_layer(*viewport, |renderer| {
                    draw_chip(
                        renderer,
                        token,
                        held,
                        palette.primary.base.color,
                        palette.primary.base.text,
                    );
                });
            }
        }

        // Text area: placeholder or current text
        draw_text_area(self, state, renderer, palette, bounds);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        shell: &mut Shell<'_, M>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<TokenInputState>();
        let bounds = layout.bounds();

        match event {
            // ── Mouse: right click ──────────────────────
            Event::Mouse(mouse::Event::ButtonPressed {
                button: mouse::Button::Right,
                ..
            }) => {
                if let Some(pos) = cursor.position_over(bounds) {
                    state.reset_blink();
                    state.all_text_selected = false;
                    for (i, token) in self.tokens.iter().enumerate() {
                        if let Some(chip) = state.token_bounds.get(i) {
                            let abs = Rectangle {
                                x: bounds.x + chip.x,
                                y: bounds.y + chip.y,
                                width: chip.width,
                                height: chip.height,
                            };
                            if abs.contains(pos) {
                                // Mirror left-click semantics so the
                                // pill highlights as the active marker
                                // before the context menu opens.
                                if !state.is_focused {
                                    state.is_focused = true;
                                    shell.publish((self.on_message)(TokenInputMessage::Focused));
                                }
                                shell.publish((self.on_message)(TokenInputMessage::SelectToken(
                                    token.id,
                                )));
                                shell.publish((self.on_message)(
                                    TokenInputMessage::TokenContextMenu(token.id, pos),
                                ));
                                shell.capture_event();
                                return;
                            }
                        }
                    }
                    // Right-click landed inside the field but not on a
                    // token - emit a field-context message so the
                    // caller can show a Paste-only menu.
                    if !state.is_focused {
                        state.is_focused = true;
                        shell.publish((self.on_message)(TokenInputMessage::Focused));
                    }
                    shell.publish((self.on_message)(TokenInputMessage::DeselectTokens));
                    shell.publish((self.on_message)(TokenInputMessage::FieldContextMenu(pos)));
                    shell.capture_event();
                }
            }

            // ── Mouse: left click ──────────────────────────
            Event::Mouse(mouse::Event::ButtonPressed {
                button: mouse::Button::Left,
                ..
            })
            | Event::Touch(iced::touch::Event::FingerPressed { .. }) => {
                // Start drag tracking if clicking on a token
                if let Some(pos) = cursor.position()
                    && bounds.contains(pos)
                {
                    for (i, token) in self.tokens.iter().enumerate() {
                        if let Some(chip) = state.token_bounds.get(i) {
                            let abs = Rectangle {
                                x: bounds.x + chip.x,
                                y: bounds.y + chip.y,
                                width: chip.width,
                                height: chip.height,
                            };
                            if abs.contains(pos) {
                                state.drag_tracking = Some((token.id, pos));
                                break;
                            }
                        }
                    }
                }
                handle_left_click(self, state, cursor, bounds, shell);
            }

            // ── Mouse move: drag detection ──────────────────
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let (Some((token_id, origin)), Some(pos)) =
                    (state.drag_tracking, cursor.position())
                {
                    let dx = pos.x - origin.x;
                    let dy = pos.y - origin.y;
                    if dx * dx + dy * dy > 16.0 {
                        // 4px threshold
                        state.drag_tracking = None;
                        let grab = self
                            .tokens
                            .iter()
                            .position(|token| token.id == token_id)
                            .and_then(|index| state.token_bounds.get(index))
                            .map_or(iced::Vector::ZERO, |chip| {
                                origin - Point::new(bounds.x + chip.x, bounds.y + chip.y)
                            });
                        state.dragging = Some((token_id, grab));
                        shell.publish((self.on_message)(TokenInputMessage::DragStarted(token_id)));
                    }
                }
                // The held bubble is drawn at the pointer: follow it.
                if state.dragging.is_some() {
                    shell.request_redraw();
                }
            }

            // ── Mouse up: end the drag, or cancel its tracking ──
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.drag_tracking = None;
                if state.dragging.take().is_some() {
                    shell.publish((self.on_message)(TokenInputMessage::DragReleased));
                }
            }

            // ── Keyboard events (only when focused) ────────
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modifiers,
                text,
                ..
            }) if state.is_focused => {
                state.reset_blink();
                shell.request_redraw();
                handle_key_press(self, state, key, modifiers, text.as_deref(), shell);
            }

            // ── Async clipboard read completing (paste) ─────
            Event::Clipboard(clipboard::Event::Read(content)) if state.pending_paste => {
                state.pending_paste = false;
                if state.is_focused
                    && let Ok(content) = content
                    && let clipboard::Content::Text(text) = content.as_ref()
                {
                    state.reset_blink();
                    if !text.contains([';', ',', '\n', '\r'])
                        && import::parse_recipient_list(text).is_empty()
                    {
                        insert_text(self, state, text, shell);
                    } else {
                        state.all_text_selected = false;
                        shell.publish((self.on_message)(TokenInputMessage::Paste(text.clone())));
                        shell.capture_event();
                    }
                }
            }
            Event::InputMethod(input_method::Event::Commit(text)) if state.is_focused => {
                state.preedit = None;
                state.reset_blink();
                insert_text(self, state, text, shell);
            }
            Event::InputMethod(input_method::Event::Preedit(text, selection))
                if state.is_focused =>
            {
                state.preedit = (!text.is_empty()).then(|| input_method::Preedit {
                    content: text.clone(),
                    selection: selection.clone(),
                    text_size: Some(iced::Pixels(TEXT_LG)),
                });
                shell.request_redraw();
            }
            Event::Window(iced::window::Event::Unfocused) => {
                state.next_blink = None;
                state.caret_hidden = true;
                state.pending_paste = false;
                state.preedit = None;
            }
            Event::Window(iced::window::Event::Focused) if state.is_focused => {
                state.reset_blink();
                shell.request_redraw();
            }
            Event::Window(iced::window::Event::RedrawRequested(now)) if state.is_focused => {
                if let Some(next) = &mut state.next_blink {
                    if *now >= *next {
                        state.caret_hidden = !state.caret_hidden;
                        *next = *now + TokenInputState::BLINK;
                    }
                    if self.selected_token.is_none() && !state.all_text_selected {
                        shell.request_redraw_at(*next);
                    }
                    shell.request_input_method(&InputMethod::Enabled {
                        cursor: super::render::caret_bounds(self, state, bounds),
                        purpose: input_method::Purpose::Normal,
                        preedit: state.preedit.as_ref().map(input_method::Preedit::as_ref),
                    });
                }
            }

            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<TokenInputState>();
        let bounds = layout.bounds();

        if state.dragging.is_some() {
            return mouse::Interaction::Grabbing;
        }

        if let Some(pos) = cursor.position()
            && bounds.contains(pos)
        {
            for chip in &state.token_bounds {
                let abs = Rectangle {
                    x: bounds.x + chip.x,
                    y: bounds.y + chip.y,
                    width: chip.width,
                    height: chip.height,
                };
                if abs.contains(pos) {
                    return mouse::Interaction::Pointer;
                }
            }
            return mouse::Interaction::Text;
        }

        mouse::Interaction::default()
    }
}

/// How much of a bubble stays visible in its row while it is dragged.
const DRAG_SOURCE_ALPHA: f32 = 0.35;

/// Paint one recipient bubble: its rounded background, the group icon when
/// it stands for a group, and its label.
fn draw_chip(
    renderer: &mut iced::Renderer,
    token: &Token,
    abs: Rectangle,
    background: iced::Color,
    text_color: iced::Color,
) {
    renderer.fill_quad(
        renderer::Quad {
            bounds: abs,
            border: border::Border {
                color: iced::Color::TRANSPARENT,
                width: 0.0,
                radius: TOKEN_RADIUS.into(),
            },
            ..renderer::Quad::default()
        },
        background,
    );

    // Group icon prefix for group tokens. Position the icon's bounds box
    // centered against the chip's vertical midline so font line-height
    // padding can't push it off-center.
    let label_x_offset = if token.is_group {
        let icon_y = abs.y + (abs.height - TOKEN_GROUP_ICON_SIZE) / 2.0;
        draw_group_icon(
            renderer,
            Point::new(abs.x + PAD_TOKEN.left, icon_y),
            text_color,
            abs,
        );
        TOKEN_GROUP_ICON_SIZE + SPACE_XXS
    } else {
        0.0
    };

    // Chip label (with "(N)" suffix for group tokens)
    renderer.fill_text(
        iced::advanced::text::Text {
            content: chip_display_label(token),
            bounds: Size::new(
                abs.width - PAD_TOKEN.left - PAD_TOKEN.right - label_x_offset,
                abs.height,
            ),
            size: iced::Pixels(TEXT_LG),
            line_height: iced::advanced::text::LineHeight::default(),
            font: font::text(),
            align_x: iced::advanced::text::Alignment::Left,
            align_y: iced::alignment::Vertical::Center,
            shaping: iced::advanced::text::Shaping::Advanced,
            wrapping: iced::advanced::text::Wrapping::None,
            ellipsis: iced::advanced::text::Ellipsis::None,
            hint_factor: None,
        },
        Point::new(
            abs.x + PAD_TOKEN.left + label_x_offset,
            abs.y + abs.height / 2.0,
        ),
        text_color,
        abs,
    );
}

impl<'a, M: Clone + 'a> From<TokenInputWidget<'a, M>> for Element<'a, M> {
    fn from(widget: TokenInputWidget<'a, M>) -> Self {
        Self::new(widget)
    }
}
