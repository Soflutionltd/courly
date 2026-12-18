use iced::widget::{button, column, container, row, text};
use iced::{Alignment, Element, Length};
use rust_i18n::t;

use crate::icon;
use crate::ui::layout::*;
use crate::ui::theme;
use rtsk::scope::ViewScope;

use super::{Sidebar, SidebarMessage};

// ── Pinned public folders ────────────────────────────────

pub(super) fn pinned_public_folders_section(sidebar: &Sidebar) -> Element<'_, SidebarMessage> {
    let items: Vec<Element<'_, SidebarMessage>> = sidebar
        .pinned_public_folders
        .iter()
        .map(|pf| {
            let active = matches!(
                &sidebar.selected_scope,
                ViewScope::PublicFolder { folder_id, .. } if *folder_id == pf.folder_id
            );
            let label = &pf.display_name;
            let count = pf.unread_count;

            let icon_size = sidebar.text_size.scale(MAILBOX_ICON);
            let line = text::LineHeight::Absolute(icon_size.into());
            let mut row_content = row![
                icon::folder()
                    .size(icon_size)
                    .line_height(line)
                    .style(text::secondary),
                text(label)
                    .size(sidebar.text_size.scale(TEXT_XL))
                    .line_height(line)
                    .font(crate::ui::widgets::mailbox_font(active))
                    .wrapping(text::Wrapping::None)
                    .ellipsis(text::Ellipsis::End)
                    .width(Length::Fill)
                    .style(if active { text::primary } else { text::base }),
            ]
            .spacing(MAILBOX_GAP)
            .align_y(Alignment::Center)
            .width(Length::Fill);

            if count > 0 {
                row_content = row_content.push(crate::ui::widgets::mailbox_count(count, active));
            }

            let style = if active {
                theme::ButtonClass::Nav { active: true }.style()
            } else {
                theme::ButtonClass::Nav { active: false }.style()
            };

            button(
                container(row_content)
                    .padding(sidebar.density.nav_item_padding())
                    .width(Length::Fill),
            )
            .on_press(SidebarMessage::SelectPublicFolder(
                pf.account_id.clone(),
                pf.folder_id.clone(),
            ))
            .padding(0)
            .width(Length::Fill)
            .style(style)
            .into()
        })
        .collect();

    let header = text(t!("main.sidebar.public_folders"))
        .size(TEXT_XS)
        .style(text::secondary);

    let mut col = column![header].spacing(SPACE_XXXS);
    for item in items {
        col = col.push(item);
    }
    col.into()
}
