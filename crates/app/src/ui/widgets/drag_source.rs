//! A transparent wrapper that turns a press-and-move on its content into a
//! drag, for dragging an attachment out of a mail into Finder, Explorer or
//! another app.
//!
//! The wrapper sees every event before its content and never captures one,
//! so a button inside still gets its click: a press that is released
//! without moving opens the attachment as before. Two messages:
//!
//! - `on_drag`: the cursor moved past [`DRAG_THRESHOLD`] with the left
//!   button still down. The attachment is written to a file then and the
//!   native drag starts as soon as it is there; the drag takes the pointer
//!   from that point, and the release that ends it never reaches the window.
//! - `on_release`: the button came up, before the native drag took the
//!   pointer: a drag still waiting for its file is called off.

use iced::advanced::{Layout, Shell, Widget, layout, overlay, renderer, widget};
use iced::{Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector, mouse};

/// How far, in logical pixels, the cursor moves with the button down before
/// a press becomes a drag. Close to the platforms' own thresholds (AppKit
/// and GTK use 4 to 8), so a slightly shaky click still opens the file.
const DRAG_THRESHOLD: f32 = 6.0;

pub struct DragSource<'a, Message> {
    content: Element<'a, Message>,
    on_drag: Message,
    on_release: Message,
}

pub fn drag_source<'a, Message>(
    content: impl Into<Element<'a, Message>>,
    on_drag: Message,
    on_release: Message,
) -> DragSource<'a, Message> {
    DragSource {
        content: content.into(),
        on_drag,
        on_release,
    }
}

#[derive(Debug, Default)]
struct State {
    /// Where the press that may become a drag went down.
    pressed_at: Option<Point>,
    /// A drag was asked for and the button has not come up since.
    dragging: bool,
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for DragSource<'_, Message> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(&mut self, tree: &mut widget::Tree, renderer: &Renderer, limits: &layout::Limits) {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        tree.size = tree.children[0].size;
    }

    fn draw(
        &self,
        tree: &widget::Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<State>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(State::default())
    }

    fn diff(&mut self, tree: &mut widget::Tree) {
        tree.diff_children(std::slice::from_mut(&mut self.content));
    }

    fn operate(
        &mut self,
        tree: &mut widget::Tree,
        layout: Layout,
        viewport: &Rectangle,
        renderer: &Renderer,
        operation: &mut dyn widget::Operation<()>,
    ) {
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            viewport,
            renderer,
            operation,
        );
    }

    fn update(
        &mut self,
        tree: &mut widget::Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed {
                button: mouse::Button::Left,
                ..
            }) => {
                state.pressed_at = cursor.position_over(layout.bounds());
                state.dragging = false;
            }
            Event::Mouse(mouse::Event::CursorMoved { position, .. }) => {
                if let Some(origin) = state.pressed_at
                    && origin.distance(*position) >= DRAG_THRESHOLD
                {
                    state.pressed_at = None;
                    state.dragging = true;
                    shell.publish(self.on_drag.clone());
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.pressed_at = None;
                if std::mem::take(&mut state.dragging) {
                    shell.publish(self.on_release.clone());
                }
            }
            _ => {}
        }

        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &widget::Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut widget::Tree,
        layout: Layout,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
        window: Size,
    ) -> Vec<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
            window,
        )
    }
}

impl<'a, Message: Clone + 'a> From<DragSource<'a, Message>> for Element<'a, Message> {
    fn from(source: DragSource<'a, Message>) -> Self {
        Element::new(source)
    }
}
