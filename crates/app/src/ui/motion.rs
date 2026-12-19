//! Only a disclosure that the user just changed owns a moving viewport.
//! The child keeps its natural size. Layout ticks do not rebuild the mail view.
use iced::advanced::Renderer as _;
use iced::advanced::{Layout, Shell, Widget, layout, overlay, renderer, widget};
use iced::time::{Duration, Instant};
use iced::{Element, Event, Length, Rectangle, Renderer, Size, Theme, mouse, window};

const OPEN: Duration = Duration::from_millis(200);
const CLOSE: Duration = Duration::from_millis(150);
const FRAME_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);

#[cfg(target_os = "macos")]
fn reduced() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}
#[cfg(not(target_os = "macos"))]
fn reduced() -> bool {
    false
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Slide {
    started: Instant,
    sampled: Instant,
    from: f32,
    open: bool,
    duration: Duration,
}

impl Slide {
    fn new(open: bool, previous: Option<Self>, now: Instant, reduced: bool) -> Option<Self> {
        if reduced {
            return None;
        }
        let from = previous.map_or(if open { 0.0 } else { 1.0 }, |s| s.fraction(now));
        let distance = if open { 1.0 - from } else { from };
        let duration = (if open { OPEN } else { CLOSE }).mul_f32(distance);
        (!duration.is_zero()).then_some(Self {
            started: now,
            sampled: now,
            from,
            open,
            duration,
        })
    }

    fn fraction(self, now: Instant) -> f32 {
        let elapsed = now.saturating_duration_since(self.started);
        let remaining = 1.0 - (elapsed.as_secs_f32() / self.duration.as_secs_f32()).min(1.0);
        let end = if self.open { 1.0 } else { 0.0 };
        end + (self.from - end) * remaining.powi(3)
    }

    fn running(self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) < self.duration
    }

    // Occluded windows can deliver immediate redraws without display pacing.
    // Wake once per frame, or sooner for the final layout of a short reversal.
    fn next_frame(self, now: Instant) -> Option<Instant> {
        let end = self.started + self.duration;
        (now < end).then(|| (now + FRAME_INTERVAL).min(end))
    }

    pub(crate) fn horizontal<'a, M: 'a>(self, content: Element<'a, M>) -> Element<'a, M> {
        Reveal::wrap(content, self, Axis::Horizontal)
    }

    pub(crate) fn vertical<'a, M: 'a>(
        self,
        content: Element<'a, M>,
        minimum: f32,
    ) -> Element<'a, M> {
        Reveal::wrap(content, self, Axis::Vertical(minimum))
    }
}

#[derive(Debug)]
pub(crate) struct Motion<K>(Option<(K, Slide)>);

impl<K> Default for Motion<K> {
    fn default() -> Self {
        Self(None)
    }
}

impl<K: PartialEq> Motion<K> {
    pub(crate) fn start(&mut self, key: K, open: bool) {
        let now = Instant::now();
        let previous = self
            .0
            .take()
            .and_then(|(old, slide)| (old == key && slide.running(now)).then_some(slide));
        self.0 = Slide::new(open, previous, now, reduced()).map(|slide| (key, slide));
    }

    pub(crate) fn current(&self) -> Option<(&K, Slide)> {
        let now = Instant::now();
        let (key, slide) = self.0.as_ref()?;
        slide.running(now).then_some((
            key,
            Slide {
                sampled: now,
                ..*slide
            },
        ))
    }
}

/// Maintain the same widget tree through the last animation frame.
pub(crate) fn resize<'a, M: 'a>(
    content: Element<'a, M>,
    slide: Option<Slide>,
    open: bool,
    plan: super::mail_layout::MailLayout,
    divider: crate::app::Divider,
) -> Element<'a, M> {
    let select = |columns: super::mail_layout::Columns| match divider {
        crate::app::Divider::Sidebar => columns.sidebar,
        _ => columns.list,
    };
    let animated = slide.filter(|_| select(plan.settled(false)) > select(plan.settled(true)));
    Element::new(Reveal {
        content,
        slide: animated,
        axis: Axis::Resize(plan, divider, open),
    })
}

/// Once the columns reach their minimum widths, keep the reader and
/// panel in view. Scrolling left still reaches the list and folders.
pub(crate) fn workspace<'a, M: 'a>(
    content: Element<'a, M>,
    slide: Option<Slide>,
    open: bool,
    plan: super::mail_layout::MailLayout,
) -> Element<'a, M> {
    if !plan.needs_scroll() {
        return content;
    }
    let body = Element::new(Reveal {
        content,
        slide,
        axis: Axis::Workspace(plan, open),
    });
    iced::widget::scrollable(body)
        .horizontal()
        .anchor_right()
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// Keep the rendered tiles, text selection and links in the same coordinate
/// system until the new HTML layout is ready. Only the viewport changes.
pub(crate) fn page<'a, M: 'a>(content: Element<'a, M>, width: f32) -> Element<'a, M> {
    Element::new(Reveal {
        content,
        slide: None,
        axis: Axis::Page(width),
    })
}

pub(crate) fn panel<'a, M: 'a>(content: Element<'a, M>, slide: Option<Slide>) -> Element<'a, M> {
    match slide {
        Some(slide) => slide.horizontal(content),
        None => iced::widget::container(content).into(),
    }
}

enum Axis {
    Resize(super::mail_layout::MailLayout, crate::app::Divider, bool),
    Workspace(super::mail_layout::MailLayout, bool),
    Page(f32),
    Horizontal,
    Vertical(f32),
}

impl Axis {
    fn visible(&self, mut size: Size, fraction: f32) -> Size {
        match *self {
            Self::Resize(..) | Self::Workspace(..) | Self::Page(_) => (),
            Self::Horizontal => size.width = (size.width * fraction).round(),
            Self::Vertical(minimum) => {
                let floor = minimum.min(size.height);
                size.height = floor + ((size.height - floor) * fraction).round();
            }
        }
        size
    }
}

struct Reveal<'a, M> {
    content: Element<'a, M>,
    slide: Option<Slide>,
    axis: Axis,
}

impl<'a, M: 'a> Reveal<'a, M> {
    fn wrap(content: Element<'a, M>, slide: Slide, axis: Axis) -> Element<'a, M> {
        Element::new(Self {
            content,
            slide: Some(slide),
            axis,
        })
    }
}

impl<M> Widget<M, Theme, Renderer> for Reveal<'_, M> {
    fn size(&self) -> Size<Length> {
        match self.axis {
            Axis::Horizontal | Axis::Resize(..) | Axis::Workspace(..) => {
                Size::new(Length::Shrink, Length::Fill)
            }
            Axis::Page(_) | Axis::Vertical(_) => Size::new(Length::Fill, Length::Shrink),
        }
    }

    fn tag(&self) -> widget::tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> widget::tree::State {
        self.content.as_widget().state()
    }

    fn diff(&mut self, tree: &mut widget::Tree) {
        tree.diff_children(std::slice::from_mut(&mut self.content));
    }

    fn layout(&mut self, tree: &mut widget::Tree, renderer: &Renderer, limits: &layout::Limits) {
        // Every column receives the same redraw timestamp. Never read the
        // clock between laying out the folder tree, list and reader.
        let fraction = self.slide.map_or(1., |slide| slide.fraction(slide.sampled));
        let viewport = *limits;
        let limits = match self.axis {
            Axis::Resize(plan, divider, open) => {
                let columns = if self.slide.is_some() {
                    plan.at(fraction)
                } else {
                    plan.settled(open)
                };
                limits.width(if divider == crate::app::Divider::Sidebar {
                    columns.sidebar
                } else {
                    columns.list
                })
            }
            Axis::Workspace(plan, open) => {
                let position = if self.slide.is_some() || open {
                    fraction
                } else {
                    0.
                };
                let width = plan.workspace_width(position);
                layout::Limits::new(Size::ZERO, Size::new(width, limits.bounds().height))
                    .width(width)
            }
            Axis::Page(width) => {
                layout::Limits::new(Size::ZERO, Size::new(width, limits.bounds().height))
                    .width(width)
            }
            _ => *limits,
        };
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, &limits);
        tree.size = self.axis.visible(tree.children[0].size, fraction);
        if matches!(self.axis, Axis::Page(_)) {
            tree.size.width = viewport
                .resolve(Length::Fill, Length::Shrink, tree.size)
                .width;
        }
    }

    fn update(
        &mut self,
        tree: &mut widget::Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        if let Some(slide) = &mut self.slide
            && let Event::Window(window::Event::RedrawRequested(now)) = event
        {
            let Some(next) = slide.next_frame(*now) else {
                // Drop the wrapper and any folded descendants in one final view.
                shell.invalidate_widgets();
                return;
            };
            // Iced can replay the same redraw after layout.
            if *now > slide.sampled {
                slide.sampled = *now;
                shell.invalidate_layout();
            }
            shell.request_redraw_at(next);
        }
        if let Some(clip) = layout.bounds().intersection(viewport) {
            let (inner, child) = layout
                .iter_mut(&mut tree.children)
                .next()
                .expect("reveal has one child");
            let cursor = if cursor.is_over(clip) {
                cursor
            } else {
                mouse::Cursor::Unavailable
            };
            self.content
                .as_widget_mut()
                .update(child, event, inner, cursor, renderer, shell, &clip);
        }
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
        if let Some(clip) = layout.bounds().intersection(viewport) {
            let (inner, child) = layout
                .iter(&tree.children)
                .next()
                .expect("reveal has one child");
            renderer.with_layer(clip, |renderer| {
                self.content
                    .as_widget()
                    .draw(child, renderer, theme, style, inner, cursor, &clip);
            });
        }
    }

    fn mouse_interaction(
        &self,
        tree: &widget::Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        if let Some(clip) = layout.bounds().intersection(viewport)
            && cursor.is_over(clip)
        {
            let (inner, child) = layout
                .iter(&tree.children)
                .next()
                .expect("reveal has one child");
            return self
                .content
                .as_widget()
                .mouse_interaction(child, inner, cursor, &clip, renderer);
        }
        mouse::Interaction::None
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut widget::Tree,
        layout: Layout,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: iced::Vector,
        window: Size,
    ) -> Vec<overlay::Element<'b, M, Theme, Renderer>> {
        let Some(clip) = layout.bounds().intersection(viewport) else {
            return Vec::new();
        };
        let (inner, child) = layout
            .iter_mut(&mut tree.children)
            .next()
            .expect("reveal has one child");
        self.content
            .as_widget_mut()
            .overlay(child, inner, renderer, &clip, translation, window)
    }

    fn operate(
        &mut self,
        tree: &mut widget::Tree,
        layout: Layout,
        viewport: &Rectangle,
        renderer: &Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        let (inner, child) = layout
            .iter_mut(&mut tree.children)
            .next()
            .expect("reveal has one child");
        self.content
            .as_widget_mut()
            .operate(child, inner, viewport, renderer, operation);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn redraws_are_spaced_and_stop_at_the_deadline() {
        let now = Instant::now();
        let slide = Slide::new(true, None, now, false).expect("motion enabled");
        let end = now + OPEN;
        assert_eq!(slide.next_frame(now), Some(now + FRAME_INTERVAL));
        assert_eq!(slide.next_frame(end - Duration::from_millis(1)), Some(end));
        assert_eq!(slide.next_frame(end), None);
        assert_eq!(slide.next_frame(end + FRAME_INTERVAL), None);
    }

    #[test]
    fn both_directions_stop_and_reduced_motion_never_starts() {
        let now = Instant::now();
        for (opening, duration, start, end) in [(true, OPEN, 0., 1.), (false, CLOSE, 1., 0.)] {
            let slide = Slide::new(opening, None, now, false).expect("motion enabled");
            assert_eq!(slide.fraction(now), start);
            assert!(slide.running(now + duration / 2));
            assert!(!slide.running(now + duration));
            assert_eq!(slide.fraction(now + duration), end);
            assert!(Slide::new(opening, None, now, true).is_none());
        }
    }
    #[test]
    fn reversing_follows_the_visible_edge() {
        let now = Instant::now();
        let slide = Slide::new(true, None, now, false).expect("motion enabled");
        let half = now + OPEN / 2;
        let reverse = Slide::new(false, Some(slide), half, false).expect("motion enabled");
        assert_eq!(slide.fraction(half), 0.875);
        assert_eq!(reverse.fraction(half), slide.fraction(half));
        assert!(reverse.duration < CLOSE);
    }
    #[test]
    fn clipping_keeps_the_other_axis_and_the_message_header() {
        let whole = Size::new(300., 200.);
        assert_eq!(Axis::Horizontal.visible(whole, 0.5), Size::new(150., 200.));
        assert_eq!(
            Axis::Vertical(56.).visible(whole, 0.5),
            Size::new(300., 128.)
        );
        assert_eq!(Axis::Vertical(56.).visible(whole, 0.), Size::new(300., 56.));
    }
}
