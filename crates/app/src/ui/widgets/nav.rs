#![allow(dead_code)]

use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Element, Length, Padding, Theme};
use rtsk::db::types::UniversalUnreadCount;

use crate::ui::label_paint::LabelPaint;
use crate::ui::layout::{
    ICON_MD, ICON_XL, PAD_ICON_BTN, PAD_NAV_ITEM, PAD_SETTINGS_ROW, SPACE_XS, SPACE_XXS, TEXT_LG,
    TEXT_MD, TEXT_XS,
};
use crate::ui::theme;

use super::avatars::label_color_dot;
use super::layout::count_badge;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NavSize {
    /// Sidebar folder list - compact padding
    Compact,
    /// Settings tabs - more spacious padding
    Regular,
    /// Sidebar rows at the user's text size and density
    Sized { text: f32, icon: f32, pad: Padding },
}

/// Count to render alongside a `nav_button`. Universal sidebar entries
/// (Inbox, Drafts, Sent, ...) must pass `Universal(UniversalUnreadCount)`
/// so the "universal pill shows only synced folder counts" invariant is
/// checked at the widget boundary. A future contributor
/// who tried to route `DraftTotalCount` (synced + local) through the
/// universal pill cannot reach `Universal`, because the only constructor
/// for `UniversalUnreadCount` is `from_synced_folder_count`. Non-universal
/// entries (smart folders, label groups, settings tabs) use `General`.
#[derive(Debug, Clone, Copy)]
pub enum NavBadge {
    Universal(UniversalUnreadCount),
    General(i64),
}

impl NavBadge {
    fn as_i64(self) -> i64 {
        match self {
            Self::Universal(count) => count.as_i64(),
            Self::General(count) => count,
        }
    }
}

/// Generic navigation button used in both the sidebar and settings.
/// Accepts data only - builds its own two-slot (icon + label) structure.
/// Generic over message type so settings can use it with SettingsMessage.
pub fn nav_button<'a, M: Clone + 'a>(
    ico: Option<iced::widget::Text<'a>>,
    label: impl text::IntoFragment<'a>,
    active: bool,
    size: NavSize,
    badge: Option<NavBadge>,
    on_press: M,
) -> Element<'a, M> {
    button(nav_button_content(ico, label, active, size, badge))
        .on_press(on_press)
        .padding(0)
        .style(theme::ButtonClass::Nav { active }.style())
        .width(Length::Fill)
        .into()
}

/// A `nav_button` with a small second line under its label, such as the
/// account a favourite folder is in.
pub fn nav_button_noted<'a, M: Clone + 'a>(
    ico: Option<iced::widget::Text<'a>>,
    label: impl text::IntoFragment<'a>,
    note: Option<String>,
    active: bool,
    size: NavSize,
    badge: Option<NavBadge>,
    on_press: M,
) -> Element<'a, M> {
    button(nav_row(ico, label, note, active, size, badge, None))
        .on_press(on_press)
        .padding(0)
        .style(theme::ButtonClass::Nav { active }.style())
        .width(Length::Fill)
        .into()
}

/// The padded inside of a `nav_button`, for callers that wrap it in their
/// own interaction (the reorderable sidebar rows).
pub fn nav_button_content<'a, M: 'a>(
    ico: Option<iced::widget::Text<'a>>,
    label: impl text::IntoFragment<'a>,
    active: bool,
    size: NavSize,
    badge: Option<NavBadge>,
) -> Element<'a, M> {
    nav_row(ico, label, None, active, size, badge, None)
}

pub fn folder_button_content<'a, M: 'a>(
    id: &str,
    ico: iced::widget::Text<'a>,
    label: impl text::IntoFragment<'a>,
    active: bool,
    size: NavSize,
    badge: Option<NavBadge>,
) -> Element<'a, M> {
    nav_row(Some(ico), label, None, active, size, badge, Some(id))
}

fn folder_asset(id: &str) -> Option<&'static [u8]> {
    Some(match id {
        "INBOX" => include_bytes!("../../../../../assets/azur/inbox.svg"),
        "STARRED" => include_bytes!("../../../../../assets/azur/star.svg"),
        "SENT" => include_bytes!("../../../../../assets/azur/send.svg"),
        "archive" => include_bytes!("../../../../../assets/azur/archive.svg"),
        "TRASH" => include_bytes!("../../../../../assets/azur/trash.svg"),
        "SPAM" => include_bytes!("../../../../../assets/azur/alert.svg"),
        "DRAFT" => include_bytes!("../../../../../assets/azur/draft.svg"),
        _ => return None,
    })
}

pub fn mailbox_font(selected: bool) -> iced::Font {
    let mut font = crate::font::text();
    if selected {
        font.weight = iced::font::Weight::Medium;
    }
    font
}

pub fn mailbox_count<'a, M: 'a>(count: i64, selected: bool) -> Element<'a, M> {
    let mut font = crate::font::monospace();
    font.weight = iced::font::Weight::Medium;
    text(count.to_string())
        .font(font)
        .size(crate::ui::layout::TEXT_SM)
        .line_height(text::LineHeight::Absolute(14.0.into()))
        .style(if selected {
            theme::TextClass::Accent.style()
        } else {
            theme::TextClass::Tertiary.style()
        })
        .into()
}

fn nav_row<'a, M: 'a>(
    ico: Option<iced::widget::Text<'a>>,
    label: impl text::IntoFragment<'a>,
    note: Option<String>,
    active: bool,
    size: NavSize,
    badge: Option<NavBadge>,
    folder: Option<&str>,
) -> Element<'a, M> {
    let label_style: fn(&Theme) -> text::Style = if active {
        theme::TextClass::Accent.style()
    } else {
        theme::TextClass::Default.style()
    };
    let icon_style: fn(&Theme) -> text::Style = if active {
        theme::TextClass::Accent.style()
    } else {
        theme::TextClass::Muted.style()
    };
    let pad = match size {
        NavSize::Compact => PAD_NAV_ITEM,
        NavSize::Regular => PAD_SETTINGS_ROW,
        NavSize::Sized { pad, .. } => pad,
    };
    let icon_size = match size {
        NavSize::Compact => ICON_MD,
        NavSize::Regular => ICON_XL,
        NavSize::Sized { icon, .. } => icon,
    };
    let text_size = match size {
        NavSize::Compact => TEXT_MD,
        NavSize::Regular => TEXT_LG,
        NavSize::Sized { text, .. } => text,
    };

    let sidebar = matches!(size, NavSize::Sized { .. });
    let gap = if sidebar {
        crate::ui::layout::MAILBOX_GAP
    } else {
        SPACE_XS
    };
    let mut content = row![].spacing(gap).align_y(Alignment::Center);

    if let Some(ico) = ico {
        let asset = folder.and_then(folder_asset);
        let tint = folder.map(theme::azur::folder);
        if let Some(bytes) = asset {
            let filled = iced::widget::svg(iced::widget::svg::Handle::from_memory(bytes))
                .width(icon_size)
                .height(icon_size)
                .style(move |theme, _| iced::widget::svg::Style {
                    color: if theme::azur::active(theme) {
                        tint
                    } else {
                        Some(
                            icon_style(theme)
                                .color
                                .unwrap_or_else(|| theme.palette().background.base.text),
                        )
                    },
                });
            content = content.push(filled);
        } else {
            let ico = if sidebar {
                ico.line_height(text::LineHeight::Absolute(icon_size.into()))
            } else {
                ico
            };
            content = content.push(ico.size(icon_size).style(move |theme: &Theme| {
                if theme::azur::active(theme) && !active && tint.is_some() {
                    text::Style { color: tint }
                } else {
                    icon_style(theme)
                }
            }));
        }
    }

    let label = text(label);
    let label = if sidebar {
        label.line_height(text::LineHeight::Absolute(icon_size.into()))
    } else {
        label
    };
    let label = label.size(text_size).style(label_style).font(if sidebar {
        mailbox_font(active)
    } else if active {
        crate::font::text_semibold()
    } else {
        crate::font::text()
    });
    content = match note {
        None => content.push(
            container(
                label
                    .wrapping(text::Wrapping::None)
                    .ellipsis(text::Ellipsis::End),
            )
            .width(Length::Fill)
            .align_y(Alignment::Center),
        ),
        Some(note) => content.push(
            column![
                label,
                text(note)
                    .size(TEXT_XS)
                    .style(theme::TextClass::Tertiary.style())
                    .wrapping(text::Wrapping::None)
                    .ellipsis(text::Ellipsis::End),
            ]
            .width(Length::Fill),
        ),
    };

    if let Some(count) = badge.map(NavBadge::as_i64)
        && count > 0
    {
        content = content.push(if sidebar {
            mailbox_count(count, active)
        } else {
            count_badge(count)
        });
    }

    container(content).padding(pad).width(Length::Fill).into()
}

pub struct NavItem<'a> {
    pub label: &'a str,
    pub id: &'a str,
    pub unread: i64,
}

pub fn nav_group<'a, M: Clone + 'a>(
    items: &[NavItem<'a>],
    selection: &'a types::SidebarSelection,
    on_select: impl Fn(types::SidebarSelection) -> M,
) -> Element<'a, M> {
    let mut col = column![].spacing(SPACE_XXS);
    for item in items {
        let item_sel = crate::ui::sidebar::universal_folder_selection(item.id);
        let is_active = *selection == item_sel;
        let on_press = on_select(item_sel);
        col = col.push(nav_button(
            None,
            item.label,
            is_active,
            NavSize::Compact,
            Some(NavBadge::General(item.unread)),
            on_press,
        ));
    }
    col.into()
}

pub fn label_nav_item<'a, M: Clone + 'a>(
    name: &'a str,
    _id: &'a str,
    paint: LabelPaint,
    active: bool,
    unread: i64,
    on_press: M,
) -> Element<'a, M> {
    let lbl_style: fn(&Theme) -> text::Style = if active {
        theme::TextClass::Accent.style()
    } else {
        text::secondary
    };

    let mut content = row![
        label_color_dot(paint),
        container(text(name).size(TEXT_MD).style(lbl_style)).align_y(Alignment::Center),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);

    if unread > 0 {
        content = content
            .push(Space::new().width(Length::Fill))
            .push(count_badge(unread));
    }

    button(content)
        .on_press(on_press)
        .padding(PAD_ICON_BTN)
        .style(theme::ButtonClass::Nav { active }.style())
        .width(Length::Fill)
        .into()
}
