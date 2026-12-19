//! The command toolbar above the mail panes, arranged by the user as in
//! Outlook: buttons that don't fit go under "…", a right-click removes
//! one, and the customize panel adds, reorders and removes them by drag.

mod view;

pub use view::{compose_toolbar, toolbar};

use cmdk::CommandId;
use iced::{Point, Vector};
use serde::{Deserialize, Serialize};

use types::SidebarSelection;

use crate::icon;

/// Whether the bar leads with "Not Junk": only in the Junk folder, and not
/// while the user rearranges their own buttons.
fn shows_not_junk(selection: &SidebarSelection, customizing: bool) -> bool {
    selection.is_spam() && !customizing
}

/// A button the toolbar can hold. Stored by name in `toolbar_layout`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolbarItem {
    Delete,
    Archive,
    /// Block the sender, as Outlook's toolbar does. A bar saved when this
    /// slot was the junk button gets Block in its place.
    #[serde(alias = "junk")]
    Block,
    Move,
    Flag,
    ReadUnread,
    MarkAllRead,
    Snooze,
    Reply,
    ReplyAll,
    Forward,
    ForwardAsAttachment,
    CreateMeeting,
    Print,
    Pin,
    Mute,
    Categorize,
    Sync,
    Undo,
    Redo,
    Unsubscribe,
    Extension(String),
}

impl ToolbarItem {
    /// Every button, in the customize panel's order.
    pub const ALL: [Self; 21] = [
        Self::Delete,
        Self::Archive,
        Self::Block,
        Self::Move,
        Self::Flag,
        Self::ReadUnread,
        Self::MarkAllRead,
        Self::Snooze,
        Self::Reply,
        Self::ReplyAll,
        Self::Forward,
        Self::ForwardAsAttachment,
        Self::CreateMeeting,
        Self::Print,
        Self::Pin,
        Self::Mute,
        Self::Categorize,
        Self::Sync,
        Self::Undo,
        Self::Redo,
        Self::Unsubscribe,
    ];

    fn command(&self) -> Option<CommandId> {
        Some(match self {
            Self::Delete => CommandId::EmailTrash,
            Self::Archive => CommandId::EmailArchive,
            Self::Block => CommandId::EmailBlockSender,
            Self::Move => CommandId::EmailMoveToFolder,
            Self::Flag => CommandId::EmailStar,
            Self::ReadUnread => CommandId::EmailMarkRead,
            Self::MarkAllRead => CommandId::EmailMarkAllRead,
            Self::Snooze => CommandId::EmailSnooze,
            Self::Reply => CommandId::ComposeReply,
            Self::ReplyAll => CommandId::ComposeReplyAll,
            Self::Forward => CommandId::ComposeForward,
            Self::ForwardAsAttachment => CommandId::ComposeForwardAsAttachment,
            Self::CreateMeeting => CommandId::CalendarMeetingFromEmail,
            Self::Print => CommandId::EmailPrint,
            Self::Pin => CommandId::EmailPin,
            Self::Mute => CommandId::EmailMute,
            Self::Categorize => CommandId::EmailAddLabel,
            Self::Sync => CommandId::AppSyncFolder,
            Self::Undo => CommandId::Undo,
            Self::Redo => CommandId::Redo,
            Self::Unsubscribe => CommandId::EmailUnsubscribe,
            Self::Extension(_) => return None,
        })
    }

    fn icon<'a>(&self) -> iced::widget::Text<'a> {
        match self {
            Self::Delete => icon::trash(),
            Self::Archive => icon::archive(),
            Self::Block => icon::user_x(),
            Self::Move => icon::folder(),
            Self::Flag => icon::flag(),
            Self::ReadUnread => icon::mail(),
            Self::MarkAllRead => icon::mail_check(),
            Self::Snooze => icon::clock(),
            Self::Reply => icon::reply(),
            Self::ReplyAll => icon::reply_all(),
            Self::Forward => icon::forward(),
            Self::ForwardAsAttachment => icon::paperclip(),
            Self::CreateMeeting => icon::calendar_plus(),
            Self::Print => icon::printer(),
            Self::Pin => icon::pin(),
            Self::Mute => icon::bell(),
            Self::Categorize => icon::tag(),
            Self::Sync => icon::refresh(),
            Self::Undo => icon::undo(),
            Self::Redo => icon::redo(),
            Self::Unsubscribe => icon::x(),
            Self::Extension(id) if id == crate::extension_store::TEMPLATES => {
                icon::layout_template()
            }
            Self::Extension(_) => icon::puzzle(),
        }
    }
}

/// Whether the buttons show their name next to the icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelMode {
    #[default]
    Adaptive,
    Always,
    Never,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolbarLayout {
    pub items: Vec<ToolbarItem>,
    pub labels: LabelMode,
}

impl Default for ToolbarLayout {
    fn default() -> Self {
        Self {
            items: vec![
                ToolbarItem::Delete,
                ToolbarItem::Archive,
                ToolbarItem::Block,
                ToolbarItem::Move,
                ToolbarItem::Categorize,
                ToolbarItem::Flag,
                ToolbarItem::ReadUnread,
                ToolbarItem::Snooze,
                ToolbarItem::Reply,
                ToolbarItem::ReplyAll,
                ToolbarItem::Forward,
            ],
            labels: LabelMode::Adaptive,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct StoredLayout {
    items: Vec<serde_json::Value>,
    #[serde(default)]
    labels: LabelMode,
}

impl ToolbarLayout {
    /// Read the stored layout. Names this version doesn't know (a button
    /// from a newer release) are skipped rather than failing the whole bar.
    pub fn parse(json: Option<&str>) -> Self {
        let Some(json) = json else {
            return Self::default();
        };
        let stored: StoredLayout = match serde_json::from_str(json) {
            Ok(stored) => stored,
            Err(e) => {
                log::warn!("toolbar_layout unreadable, using the default toolbar: {e}");
                return Self::default();
            }
        };
        let mut items = Vec::new();
        for value in stored.items {
            if let Ok(item) = serde_json::from_value::<ToolbarItem>(value)
                && !items.contains(&item)
            {
                items.push(item);
            }
        }
        Self {
            items,
            labels: stored.labels,
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::json!({ "items": self.items, "labels": self.labels }).to_string()
    }

    /// Put `item` at `target`, moving it if it is already on the bar.
    fn place(&mut self, item: ToolbarItem, target: DropTarget) {
        let mut index = match target {
            DropTarget::Before(index) => index,
            DropTarget::End => self.items.len(),
        };
        if let Some(current) = self.items.iter().position(|other| other == &item) {
            self.items.remove(current);
            if current < index {
                index -= 1;
            }
        }
        self.items.insert(index.min(self.items.len()), item);
    }
}

/// Where a drag started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DragSource {
    /// A button on the bar, by position.
    Bar(usize),
    /// A tile of the customize panel.
    Catalog(ToolbarItem),
}

/// Where a dragged button would land.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropTarget {
    Before(usize),
    End,
}

/// Movement below this many pixels is a click, not a drag.
const DRAG_THRESHOLD: f32 = 4.0;

/// How long the gap for a dragged button takes to open or to close: long
/// enough to see the neighbours slide, short enough to keep up with the
/// pointer.
const GAP_SLIDE: std::time::Duration = std::time::Duration::from_millis(140);

/// A gap on its way open or shut: where it is, when it set off and how far
/// open it was then, so one caught mid-way carries on from where it is.
#[derive(Debug, Clone, Copy, PartialEq)]
struct GapSlide {
    slot: DropTarget,
    since: std::time::Instant,
    from: f32,
}

impl GapSlide {
    /// How far this slide has run, 0 to 1, eased out.
    fn run(&self, now: std::time::Instant) -> f32 {
        let elapsed = now.saturating_duration_since(self.since).as_secs_f32();
        let linear = (elapsed / GAP_SLIDE.as_secs_f32()).clamp(0.0, 1.0);
        1.0 - (1.0 - linear).powi(3)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolbarDrag {
    pub source: DragSource,
    pub target: Option<DropTarget>,
    pub cursor: Option<Point>,
    origin: Option<Point>,
    pub moved: bool,
    /// The gap opening at `target`. `None` when it is fully open, as on
    /// the slot a bar button is lifted from.
    opening: Option<GapSlide>,
    /// The gap closing where the pointer just left.
    closing: Option<GapSlide>,
}

impl ToolbarDrag {
    /// How far open the gap at `slot` is, 0 to 1.
    pub fn gap(&self, slot: DropTarget, now: std::time::Instant) -> f32 {
        if self.target == Some(slot) {
            return self
                .opening
                .filter(|slide| slide.slot == slot)
                .map_or(1.0, |slide| {
                    slide.from + (1.0 - slide.from) * slide.run(now)
                });
        }
        self.closing
            .filter(|slide| slide.slot == slot)
            .map_or(0.0, |slide| slide.from * (1.0 - slide.run(now)))
    }

    /// Whether a gap is still sliding, so the bar must keep redrawing.
    pub fn is_sliding(&self, now: std::time::Instant) -> bool {
        [self.opening, self.closing]
            .into_iter()
            .flatten()
            .any(|slide| slide.run(now) < 1.0)
    }

    /// Move the landing place: the gap there starts to open, the one left
    /// behind starts to close.
    fn retarget(&mut self, target: Option<DropTarget>) {
        if self.target == target {
            return;
        }
        let now = std::time::Instant::now();
        self.closing = self.target.map(|slot| GapSlide {
            slot,
            since: now,
            from: self.gap(slot, now),
        });
        self.opening = target.map(|slot| GapSlide {
            slot,
            since: now,
            from: self.gap(slot, now),
        });
        self.target = target;
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ToolbarMenu {
    Extensions,
    /// Right-click on a button, `offset` from its corner.
    Item {
        index: usize,
        offset: Vector,
    },
    /// Right-click on empty toolbar space, at this window position.
    Background(Point),
}

#[derive(Debug, Default)]
pub struct Toolbar {
    pub layout: ToolbarLayout,
    pub overflow_open: bool,
    pub menu: Option<ToolbarMenu>,
    pub customizing: bool,
    pub extensions_tab: bool,
    pub drag: Option<ToolbarDrag>,
    /// Last pointer position while customizing, so a drag measures its
    /// movement from the press rather than from the first move after it.
    pointer: Option<Point>,
}

#[derive(Debug, Clone)]
pub enum ToolbarMessage {
    ToggleExtensions,
    ToggleOverflow,
    CloseOverflow,
    /// A button picked from the "…" menu.
    RunFromOverflow(CommandId),
    SelectExtensions(bool),
    OpenExtension(String),
    OpenItemMenu {
        index: usize,
        offset: Vector,
    },
    OpenBackgroundMenu(Point),
    CloseMenu,
    Remove(usize),
    Customize,
    Done,
    Reset,
    SetLabels(LabelMode),
    DragStart(DragSource),
    DragOver(DropTarget),
    DragLeave(DropTarget),
    CursorMoved(Point),
    DragEnd,
    /// A frame went by while a gap is sliding.
    Frame,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolbarEvent {
    Execute(CommandId),
    OpenExtension(String),
    /// The arrangement changed; carries the `toolbar_layout` JSON.
    LayoutChanged(String),
}

impl Toolbar {
    pub fn update(&mut self, message: ToolbarMessage) -> Option<ToolbarEvent> {
        match message {
            ToolbarMessage::ToggleExtensions => {
                self.menu = (!matches!(self.menu, Some(ToolbarMenu::Extensions)))
                    .then_some(ToolbarMenu::Extensions);
                self.overflow_open = false;
                None
            }
            ToolbarMessage::ToggleOverflow => {
                self.overflow_open = !self.overflow_open;
                self.menu = None;
                None
            }
            ToolbarMessage::CloseOverflow => {
                self.overflow_open = false;
                None
            }
            ToolbarMessage::SelectExtensions(selected) => {
                self.extensions_tab = selected;
                self.drag = None;
                None
            }
            ToolbarMessage::OpenExtension(id) => {
                self.menu = None;
                self.overflow_open = false;
                Some(ToolbarEvent::OpenExtension(id))
            }
            ToolbarMessage::RunFromOverflow(id) => {
                self.overflow_open = false;
                Some(ToolbarEvent::Execute(id))
            }
            ToolbarMessage::OpenItemMenu { index, offset } => {
                if self.customizing || index >= self.layout.items.len() {
                    return None;
                }
                self.overflow_open = false;
                self.menu = Some(ToolbarMenu::Item { index, offset });
                None
            }
            ToolbarMessage::OpenBackgroundMenu(point) => {
                if self.customizing {
                    return None;
                }
                self.overflow_open = false;
                self.menu = Some(ToolbarMenu::Background(point));
                None
            }
            ToolbarMessage::CloseMenu => {
                self.menu = None;
                None
            }
            ToolbarMessage::Remove(index) => {
                self.menu = None;
                if index >= self.layout.items.len() {
                    return None;
                }
                self.layout.items.remove(index);
                self.changed()
            }
            ToolbarMessage::Customize => {
                self.menu = None;
                self.overflow_open = false;
                self.extensions_tab = false;
                self.customizing = true;
                None
            }
            ToolbarMessage::Done => {
                self.customizing = false;
                self.drag = None;
                None
            }
            ToolbarMessage::Reset => {
                if self.layout == ToolbarLayout::default() {
                    return None;
                }
                self.layout = ToolbarLayout::default();
                self.changed()
            }
            ToolbarMessage::SetLabels(labels) => {
                if self.layout.labels == labels {
                    return None;
                }
                self.layout.labels = labels;
                self.changed()
            }
            ToolbarMessage::DragStart(source) => {
                if !self.customizing {
                    return None;
                }
                // A press on a bar button is already over its own slot,
                // which only reports entering once the pointer moves.
                let target = match source {
                    DragSource::Bar(index) => Some(DropTarget::Before(index)),
                    DragSource::Catalog(_) => None,
                };
                self.drag = Some(ToolbarDrag {
                    source,
                    target,
                    cursor: None,
                    origin: self.pointer,
                    moved: false,
                    opening: None,
                    closing: None,
                });
                None
            }
            ToolbarMessage::DragOver(target) => {
                if let Some(drag) = self.drag.as_mut() {
                    drag.retarget(Some(target));
                }
                None
            }
            ToolbarMessage::DragLeave(target) => {
                if let Some(drag) = self.drag.as_mut()
                    && drag.target == Some(target)
                {
                    drag.retarget(None);
                }
                None
            }
            // Nothing to change: the message is the redraw a sliding gap
            // needs on each frame.
            ToolbarMessage::Frame => None,
            ToolbarMessage::CursorMoved(point) => {
                self.pointer = Some(point);
                if let Some(drag) = self.drag.as_mut() {
                    let origin = *drag.origin.get_or_insert(point);
                    drag.moved |= point.distance(origin) > DRAG_THRESHOLD;
                    drag.cursor = Some(point);
                }
                None
            }
            ToolbarMessage::DragEnd => self.drop_dragged(),
        }
    }

    /// Finish a drag: onto the bar places the button, anywhere else takes
    /// a bar button off (a panel tile dropped outside is just let go).
    fn drop_dragged(&mut self) -> Option<ToolbarEvent> {
        let drag = self.drag.take()?;
        if !drag.moved {
            return None;
        }
        let before = self.layout.items.clone();
        match (drag.source, drag.target) {
            (DragSource::Bar(index), Some(target)) => {
                let item = self.layout.items.get(index)?.clone();
                self.layout.place(item, target);
            }
            (DragSource::Bar(index), None) => {
                if index < self.layout.items.len() {
                    self.layout.items.remove(index);
                }
            }
            (DragSource::Catalog(item), Some(target)) => self.layout.place(item, target),
            (DragSource::Catalog(_), None) => {}
        }
        if self.layout.items == before {
            return None;
        }
        self.changed()
    }

    fn changed(&mut self) -> Option<ToolbarEvent> {
        self.menu = None;
        Some(ToolbarEvent::LayoutChanged(self.layout.to_json()))
    }

    /// Whether the gap of a drag is sliding, so the bar needs a redraw on
    /// each frame.
    pub fn is_sliding(&self) -> bool {
        self.drag
            .as_ref()
            .is_some_and(|drag| drag.moved && drag.is_sliding(std::time::Instant::now()))
    }

    /// Escape closes the innermost thing open. Returns whether it did.
    pub fn escape(&mut self) -> bool {
        if self.drag.take().is_some() {
            return true;
        }
        if self.menu.take().is_some() {
            return true;
        }
        if self.overflow_open {
            self.overflow_open = false;
            return true;
        }
        if self.customizing {
            self.customizing = false;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use ToolbarItem::{Archive, Block, Delete, Flag, Move, Pin};

    fn bar(items: &[ToolbarItem]) -> Toolbar {
        Toolbar {
            layout: ToolbarLayout {
                items: items.to_vec(),
                labels: LabelMode::Always,
            },
            customizing: true,
            ..Toolbar::default()
        }
    }

    fn drag(
        toolbar: &mut Toolbar,
        source: DragSource,
        over: Option<DropTarget>,
    ) -> Option<ToolbarEvent> {
        let original = match source {
            DragSource::Bar(index) => Some(DropTarget::Before(index)),
            DragSource::Catalog(_) => None,
        };
        toolbar.update(ToolbarMessage::DragStart(source));
        toolbar.update(ToolbarMessage::CursorMoved(Point::new(10.0, 10.0)));
        toolbar.update(ToolbarMessage::CursorMoved(Point::new(60.0, 12.0)));
        if let Some(target) = over {
            toolbar.update(ToolbarMessage::DragOver(target));
        } else if let Some(slot) = original {
            toolbar.update(ToolbarMessage::DragLeave(slot));
        }
        toolbar.update(ToolbarMessage::DragEnd)
    }

    #[test]
    fn the_gap_slides_open_where_the_button_lands_and_shut_where_it_left() {
        let mut toolbar = bar(&[Archive, Delete, Flag, Block, Move]);
        toolbar.update(ToolbarMessage::DragStart(DragSource::Bar(1)));
        let lifted = std::time::Instant::now();
        let drag = toolbar.drag.as_ref().expect("dragging");
        // The slot a button is lifted from is its gap, fully open at once.
        assert!((drag.gap(DropTarget::Before(1), lifted) - 1.0).abs() < f32::EPSILON);
        assert!(!drag.is_sliding(lifted));

        toolbar.update(ToolbarMessage::DragLeave(DropTarget::Before(1)));
        toolbar.update(ToolbarMessage::DragOver(DropTarget::Before(3)));
        let drag = toolbar.drag.as_ref().expect("dragging");
        let moved = drag.opening.expect("a gap opening").since;
        assert!(drag.gap(DropTarget::Before(3), moved) < 0.01);
        assert!(drag.is_sliding(moved));

        let midway = moved + GAP_SLIDE / 2;
        let opening = drag.gap(DropTarget::Before(3), midway);
        assert!(opening > 0.5 && opening < 1.0, "eased out: {opening}");

        let settled = moved + GAP_SLIDE;
        assert!((drag.gap(DropTarget::Before(3), settled) - 1.0).abs() < f32::EPSILON);
        assert!(drag.gap(DropTarget::Before(1), settled) < f32::EPSILON);
        assert!(drag.gap(DropTarget::Before(0), settled) < f32::EPSILON);
        assert!(!drag.is_sliding(settled));
    }

    #[test]
    fn dragging_a_button_right_reorders_the_bar() {
        let mut toolbar = bar(&[Delete, Archive, Block, Move]);
        let event = drag(
            &mut toolbar,
            DragSource::Bar(0),
            Some(DropTarget::Before(3)),
        );
        assert_eq!(toolbar.layout.items, vec![Archive, Block, Delete, Move]);
        assert!(matches!(event, Some(ToolbarEvent::LayoutChanged(_))));
    }

    #[test]
    fn dragging_a_button_left_and_to_the_end() {
        let mut toolbar = bar(&[Delete, Archive, Block]);
        drag(
            &mut toolbar,
            DragSource::Bar(2),
            Some(DropTarget::Before(0)),
        );
        assert_eq!(toolbar.layout.items, vec![Block, Delete, Archive]);
        drag(&mut toolbar, DragSource::Bar(0), Some(DropTarget::End));
        assert_eq!(toolbar.layout.items, vec![Delete, Archive, Block]);
    }

    #[test]
    fn a_button_dropped_off_the_bar_is_removed() {
        let mut toolbar = bar(&[Delete, Archive, Block]);
        let event = drag(&mut toolbar, DragSource::Bar(1), None);
        assert_eq!(toolbar.layout.items, vec![Delete, Block]);
        assert!(event.is_some());
    }

    #[test]
    fn a_click_on_a_bar_button_while_customizing_changes_nothing() {
        let mut toolbar = bar(&[Delete, Archive]);
        toolbar.update(ToolbarMessage::DragStart(DragSource::Bar(0)));
        toolbar.update(ToolbarMessage::CursorMoved(Point::new(10.0, 10.0)));
        toolbar.update(ToolbarMessage::CursorMoved(Point::new(12.0, 11.0)));
        toolbar.update(ToolbarMessage::DragLeave(DropTarget::Before(0)));
        assert_eq!(toolbar.update(ToolbarMessage::DragEnd), None);
        assert_eq!(toolbar.layout.items, vec![Delete, Archive]);
    }

    #[test]
    fn a_pointer_that_jumps_in_one_event_still_drags() {
        let mut toolbar = bar(&[Delete, Archive, Block]);
        toolbar.update(ToolbarMessage::CursorMoved(Point::new(80.0, 10.0)));
        toolbar.update(ToolbarMessage::DragStart(DragSource::Bar(1)));
        toolbar.update(ToolbarMessage::DragLeave(DropTarget::Before(1)));
        toolbar.update(ToolbarMessage::DragOver(DropTarget::Before(0)));
        toolbar.update(ToolbarMessage::CursorMoved(Point::new(5.0, 10.0)));
        assert!(toolbar.update(ToolbarMessage::DragEnd).is_some());
        assert_eq!(toolbar.layout.items, vec![Archive, Delete, Block]);
    }

    #[test]
    fn a_panel_tile_adds_its_button_where_it_is_dropped() {
        let mut toolbar = bar(&[Delete, Archive]);
        drag(
            &mut toolbar,
            DragSource::Catalog(Pin),
            Some(DropTarget::Before(1)),
        );
        assert_eq!(toolbar.layout.items, vec![Delete, Pin, Archive]);

        // Already on the bar: the tile moves it instead of doubling it.
        drag(
            &mut toolbar,
            DragSource::Catalog(Delete),
            Some(DropTarget::End),
        );
        assert_eq!(toolbar.layout.items, vec![Pin, Archive, Delete]);

        assert_eq!(drag(&mut toolbar, DragSource::Catalog(Flag), None), None);
        assert_eq!(toolbar.layout.items, vec![Pin, Archive, Delete]);
    }

    #[test]
    fn dragging_needs_the_customize_panel() {
        let mut toolbar = bar(&[Delete, Archive]);
        toolbar.customizing = false;
        assert_eq!(drag(&mut toolbar, DragSource::Bar(0), None), None);
        assert_eq!(toolbar.layout.items, vec![Delete, Archive]);
    }

    #[test]
    fn right_click_remove_takes_the_button_off() {
        let mut toolbar = bar(&[Delete, Archive]);
        toolbar.customizing = false;
        toolbar.update(ToolbarMessage::OpenItemMenu {
            index: 1,
            offset: Vector::new(4.0, 4.0),
        });
        let event = toolbar.update(ToolbarMessage::Remove(1));
        assert_eq!(toolbar.layout.items, vec![Delete]);
        assert!(toolbar.menu.is_none());
        assert!(event.is_some());
    }

    #[test]
    fn the_layout_survives_a_round_trip_and_skips_unknown_buttons() {
        let layout = ToolbarLayout {
            items: vec![Pin, Delete],
            labels: LabelMode::Never,
        };
        assert_eq!(ToolbarLayout::parse(Some(&layout.to_json())), layout);

        let newer = r#"{"items":["delete","teleport","delete","pin"],"labels":"never"}"#;
        assert_eq!(
            ToolbarLayout::parse(Some(newer)),
            layout_of(&[Delete, Pin], LabelMode::Never)
        );
        assert_eq!(
            ToolbarLayout::parse(Some("not json")),
            ToolbarLayout::default()
        );
        assert_eq!(ToolbarLayout::parse(None), ToolbarLayout::default());
    }

    #[test]
    fn a_bar_saved_with_the_junk_button_gets_block_in_its_place() {
        let saved = r#"{"items":["delete","junk","archive"],"labels":"always"}"#;
        assert_eq!(
            ToolbarLayout::parse(Some(saved)),
            layout_of(&[Delete, Block, Archive], LabelMode::Always)
        );
    }

    fn layout_of(items: &[ToolbarItem], labels: LabelMode) -> ToolbarLayout {
        ToolbarLayout {
            items: items.to_vec(),
            labels,
        }
    }

    #[test]
    fn installed_shortcut_can_move_between_commands_and_survive_restart() {
        let id = crate::extension_store::TEMPLATES.to_owned();
        let tile = ToolbarItem::Extension(id.clone());
        let mut toolbar = bar(&[Delete, Archive]);
        toolbar.update(ToolbarMessage::SelectExtensions(true));
        let Some(ToolbarEvent::LayoutChanged(saved)) = drag(
            &mut toolbar,
            DragSource::Catalog(tile.clone()),
            Some(DropTarget::Before(1)),
        ) else {
            panic!("missing layout")
        };
        assert_eq!(
            ToolbarLayout::parse(Some(&saved)).items,
            [Delete, tile.clone(), Archive]
        );
        drag(
            &mut toolbar,
            DragSource::Catalog(tile.clone()),
            Some(DropTarget::End),
        );
        assert_eq!(toolbar.layout.items, [Delete, Archive, tile]);
        toolbar.update(ToolbarMessage::Done);
        toolbar.update(ToolbarMessage::ToggleOverflow);
        assert_eq!(
            toolbar.update(ToolbarMessage::OpenExtension(id.clone())),
            Some(ToolbarEvent::OpenExtension(id))
        );
        assert!(!toolbar.overflow_open);
        toolbar.update(ToolbarMessage::Customize);
        assert!(!toolbar.extensions_tab);
        drag(&mut toolbar, DragSource::Bar(2), None);
        assert_eq!(toolbar.layout.items, [Delete, Archive]);
    }

    #[test]
    fn reset_restores_the_default_bar() {
        let mut toolbar = bar(&[Pin]);
        assert!(toolbar.update(ToolbarMessage::Reset).is_some());
        assert_eq!(toolbar.layout, ToolbarLayout::default());
        assert_eq!(toolbar.update(ToolbarMessage::Reset), None);
    }

    #[test]
    fn every_button_runs_a_registered_command() {
        let registry = cmdk::CommandRegistry::new();
        for item in ToolbarItem::ALL {
            let desc = registry.get(item.command().expect("built-in command"));
            assert!(desc.is_some(), "{item:?} has no registered command");
            assert!(
                desc.is_some_and(|desc| !desc.label.is_empty()),
                "{item:?} has no label"
            );
        }
    }

    #[test]
    fn not_junk_leads_the_bar_in_the_junk_folder_only() {
        use types::SystemFolder;
        let junk = SidebarSelection::Folder(SystemFolder::Spam);
        assert!(shows_not_junk(&junk, false));
        assert!(!shows_not_junk(&junk, true));
        assert!(!shows_not_junk(&SidebarSelection::Inbox, false));
        assert!(!shows_not_junk(
            &SidebarSelection::Folder(SystemFolder::Trash),
            false
        ));
    }
}
