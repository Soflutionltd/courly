use iced::widget::{button, column, container, mouse_area, row, text, tooltip};
use iced::{Alignment, Element, Length, mouse};
use rust_i18n::t;

use crate::db::Account;
use crate::icon;
use crate::ui::layout::*;
use crate::ui::theme;
use crate::ui::widgets;
use rtsk::scope::ViewScope;

use super::nav::{account_menu_items, nav_items, with_row_menu};
use super::order::scope_key;
use super::{RowMenuAnchor, Sidebar, SidebarMessage, SidebarTextSize};

/// Outlook-style folders: the unified section, then one section per
/// account in account order. Dragging an account header moves the whole
/// section.
pub(super) fn tree_view(sidebar: &Sidebar) -> Element<'_, SidebarMessage> {
    // The gap under a section is part of it, as in Outlook: a right-click
    // there creates a folder in the account above, never the one below.
    let accounts: Vec<&Account> = sidebar
        .accounts
        .iter()
        .filter(|a| !a.is_deleting && sidebar.focus.allows(&a.id))
        .collect();
    let gap_below = |is_last: bool| if is_last { 0.0 } else { SIDEBAR_SECTION_GAP };
    let mut sections = column![
        mouse_area(
            container(all_accounts_section(sidebar))
                .padding(iced::Padding::ZERO.bottom(gap_below(accounts.is_empty())))
        )
        .on_enter(SidebarMessage::PointerSection(None))
    ];
    for (position, account) in accounts.iter().enumerate() {
        let is_last = position + 1 == accounts.len();
        sections = sections.push(account_section(sidebar, account, gap_below(is_last)));
    }
    mouse_area(sections)
        .on_release(SidebarMessage::SectionDragEnd)
        .on_exit(SidebarMessage::SectionDragCancel)
        .into()
}

fn section_chevron<'a>(expanded: bool) -> iced::widget::Text<'a> {
    let chevron = if expanded {
        icon::chevron_down()
    } else {
        icon::chevron_right()
    };
    chevron.size(ICON_SM)
}

fn section_rows<'a>(
    sidebar: &'a Sidebar,
    scope: &ViewScope,
    expanded: bool,
    single: bool,
) -> Option<Element<'a, SidebarMessage>> {
    let motion = sidebar.motion.current().and_then(|(branch, slide)| {
        let matches = match branch {
            super::Branch::Account(id) => !single && *id == scope_key(scope),
            super::Branch::All => single,
            super::Branch::Folder(_) => false,
        };
        (matches && sidebar.folder_query.is_empty()).then_some(slide)
    });
    if let Some(slide) = motion {
        Some(slide.vertical(nav_items(sidebar, scope), 0.0))
    } else {
        expanded.then(|| {
            container(nav_items(sidebar, scope))
                .width(Length::Fill)
                .into()
        })
    }
}

fn all_accounts_section(sidebar: &Sidebar) -> Element<'_, SidebarMessage> {
    let scope = ViewScope::AllAccounts;
    let key = scope_key(&scope);
    let expanded = !sidebar.folder_query.is_empty() || !sidebar.collapsed_sections.contains(&key);
    let header = button(
        row![
            text(t!("main.sidebar.all_accounts").to_uppercase())
                .size(TEXT_SM)
                .font(crate::font::section())
                .style(text::secondary)
                .width(Length::Fill)
                .wrapping(text::Wrapping::None)
                .ellipsis(text::Ellipsis::End),
            section_chevron(expanded)
        ]
        .align_y(Alignment::Center),
    )
    .padding(PAD_NAV_ITEM)
    .width(Length::Fill)
    .style(theme::ButtonClass::Ghost.style())
    .on_press(SidebarMessage::ToggleSection(key));
    let mut section = column![header].spacing(SPACE_XXS);
    section = section.extend(section_rows(sidebar, &scope, expanded, false));
    section.into()
}

/// The folders of a lone account, under its name in place of the unified
/// section of the tree.
pub(super) fn sole_scope_section(sidebar: &Sidebar) -> Element<'_, SidebarMessage> {
    let account = match &sidebar.selected_scope {
        ViewScope::Account(id) => sidebar.accounts.iter().find(|a| a.id == *id),
        _ => None,
    }
    .or_else(|| {
        sidebar
            .accounts
            .iter()
            .find(|a| !a.is_deleting && sidebar.focus.allows(&a.id))
    });
    let label = account.map_or_else(
        || t!("main.sidebar.all_accounts"),
        |account| account_label(account).into(),
    );
    let header = top_title_row(
        sidebar.folders_expanded,
        label,
        sidebar.text_size,
        account
            .and_then(|account| sidebar.account_issues.get(&account.id))
            .copied(),
        SidebarMessage::ToggleFolders,
    );
    let mut section = column![header].spacing(SPACE_XXS);
    section = section.extend(section_rows(
        sidebar,
        &sidebar.selected_scope,
        sidebar.folders_expanded,
        true,
    ));
    section.into()
}

/// The switcher above the tree owns the add-account action.
fn top_title_row<'a>(
    expanded: bool,
    label: impl text::IntoFragment<'a>,
    text_size: SidebarTextSize,
    issue: Option<crate::ui::status_bar::AccountIssue>,
    on_toggle: SidebarMessage,
) -> Element<'a, SidebarMessage> {
    button(title_row(expanded, label, text_size, issue))
        .on_press(on_toggle)
        .padding(PAD_SIDEBAR_SECTION_TITLE)
        .style(theme::ButtonClass::Ghost.style())
        .width(Length::Fill)
        .into()
}

fn account_label(account: &Account) -> &str {
    [
        account.account_name.as_deref(),
        account.display_name.as_deref(),
    ]
    .into_iter()
    .flatten()
    .map(str::trim)
    .find(|name| !name.is_empty() && !name.contains('@'))
    .unwrap_or_else(|| {
        account
            .email
            .split_once('@')
            .map_or(&account.email, |(local, _)| local)
    })
}

/// The mark on the title of an account in a standing state that needs the
/// user, with the reason on hover. It offers no action of its own, and
/// never to remove the account: that is how mail gets lost.
fn issue_mark<'a>(issue: crate::ui::status_bar::AccountIssue) -> Element<'a, SidebarMessage> {
    use crate::ui::status_bar::AccountIssue;
    let reason = match issue {
        AccountIssue::MailboxRefused => t!("main.sidebar.mailbox_refused"),
        AccountIssue::SubscriptionLapsed => t!("main.sidebar.subscription_lapsed"),
        AccountIssue::NeedsReauth => t!("main.sidebar.account_needs_reauth"),
        AccountIssue::Paused => t!("main.sidebar.account_paused"),
        AccountIssue::SyncInterrupted => t!("main.sidebar.sync_interrupted"),
        AccountIssue::FolderInterrupted => t!("main.sidebar.folder_interrupted"),
        AccountIssue::DomainExpiring { days_left } if days_left < 0 => {
            t!("main.sidebar.domain_expired")
        }
        AccountIssue::DomainExpiring { days_left } => {
            t!("main.sidebar.domain_expiring", days = days_left)
        }
    };
    tooltip(
        icon::alert_triangle().size(ICON_MD).style(text::danger),
        container(
            text(reason)
                .size(TEXT_XS)
                .style(theme::TextClass::OnPrimary.style()),
        )
        .padding(PAD_BADGE)
        .width(SUBSCRIPTION_TIP_WIDTH)
        .style(theme::ContainerClass::Floating.style()),
        tooltip::Position::Bottom,
    )
    .into()
}

/// Width the reason of a mark wraps at: it is a sentence, not a label.
const SUBSCRIPTION_TIP_WIDTH: f32 = 260.0;

fn account_section<'a>(
    sidebar: &'a Sidebar,
    account: &'a Account,
    gap_below: f32,
) -> Element<'a, SidebarMessage> {
    let scope = ViewScope::Account(account.id.clone());
    let expanded =
        !sidebar.folder_query.is_empty() || !sidebar.collapsed_sections.contains(&account.id);
    let label = account_label(account);

    let details = text(label)
        .size(sidebar.text_size.scale(TEXT_XL))
        .font(crate::font::text_semibold())
        .width(Length::Fill)
        .wrapping(text::Wrapping::None)
        .ellipsis(text::Ellipsis::End);
    let mut title = row![widgets::avatar_circle(label, AVATAR_THREAD_CARD), details]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center);
    if let Some(issue) = sidebar.account_issues.get(&account.id) {
        title = title.push(issue_mark(*issue));
    }
    let title = title.push(section_chevron(expanded));

    let mut header: Element<'a, SidebarMessage> = mouse_area(
        container(title)
            .padding(PAD_SIDEBAR_SECTION_TITLE)
            .width(Length::Fill),
    )
    .on_press(SidebarMessage::SectionPress(account.id.clone()))
    .on_release(SidebarMessage::SectionRelease(account.id.clone()))
    .on_right_press(SidebarMessage::OpenAccountMenu(account.id.clone()))
    .interaction(mouse::Interaction::Pointer)
    .into();
    if let Some(drag) = sidebar.section_drag.as_ref().filter(|drag| drag.moved) {
        let class = if drag.from == account.id {
            Some(theme::ContainerClass::DraggingRow)
        } else if drag.target.as_deref() == Some(account.id.as_str()) {
            Some(theme::ContainerClass::DropTarget)
        } else {
            None
        };
        if let Some(class) = class {
            header = container(header)
                .style(class.style())
                .width(Length::Fill)
                .into();
        }
    }

    if sidebar.row_menu.as_ref() == Some(&RowMenuAnchor::Account(account.id.clone())) {
        header = with_row_menu(&scope, header, account_menu_items(sidebar, &account.id));
    }

    let mut section = column![header].spacing(SPACE_XXS);
    section = section.extend(section_rows(sidebar, &scope, expanded, false));
    mouse_area(container(section).padding(iced::Padding::ZERO.bottom(gap_below)))
        .on_enter(SidebarMessage::SectionHover(account.id.clone()))
        .into()
}

/// Fold chevron and bold section name.
fn title_row<'a>(
    expanded: bool,
    label: impl text::IntoFragment<'a>,
    text_size: SidebarTextSize,
    issue: Option<crate::ui::status_bar::AccountIssue>,
) -> Element<'a, SidebarMessage> {
    row![
        text(label)
            .size(text_size.scale(TEXT_XL))
            .font(crate::font::text_bold())
            .style(text::base)
            .width(Length::Fill)
            .wrapping(text::Wrapping::None)
            .ellipsis(text::Ellipsis::End),
        issue.map(issue_mark),
        section_chevron(expanded).style(theme::TextClass::Tertiary.style())
    ]
    .align_y(Alignment::Center)
    .into()
}
