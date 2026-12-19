use cmdk::{CommandContext, CommandId, CommandRegistry};
use iced::widget::{
    Space, button, checkbox, column, container, mouse_area, responsive, row, scrollable, text,
};
use iced::{Alignment, Element, Length, Padding, Size, Vector, mouse};
use rust_i18n::t;
use types::SidebarSelection;

use super::{DragSource, DropTarget, LabelMode, Toolbar, ToolbarItem, ToolbarMenu, ToolbarMessage};
use crate::icon;
use crate::message::Message;
use crate::ui::anchored_overlay::{AnchorPosition, AnchoredOverlay, anchored_overlay};
use crate::ui::category_menu::{CategoryMenu, CategoryMenuMessage};
use crate::ui::layout::*;
use crate::ui::move_menu::{MoveMenu, MoveMenuMessage};
use crate::ui::side_panel::{SidePanelMessage, extensions::Registry};
use crate::ui::theme;
use crate::ui::widgets;

/// One bar button, resolved against the current selection.
#[derive(Debug, Clone)]
struct Resolved {
    item: ToolbarItem,
    index: usize,
    label: String,
    available: bool,
}

fn resolve(
    state: &Toolbar,
    registry: &CommandRegistry,
    ctx: &CommandContext,
    extensions: &Registry,
) -> Vec<Resolved> {
    state
        .layout
        .items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let (label, available) = if let ToolbarItem::Extension(id) = item {
                (extensions.shortcut_label(id)?, true)
            } else {
                let desc = registry.get(item.command()?)?;
                (
                    crate::i18n::command(desc.resolved_label(ctx)).into_owned(),
                    (desc.is_available)(ctx),
                )
            };
            Some(Resolved {
                item: item.clone(),
                index,
                label,
                available,
            })
        })
        .collect()
}

/// The neutral name of a button ("Mark Read" rather than its current
/// toggle state), for the customize panel and the dragged button.
fn catalog_label(
    registry: &CommandRegistry,
    item: &ToolbarItem,
    extensions: &Registry,
) -> Option<String> {
    if let ToolbarItem::Extension(id) = item {
        return extensions.shortcut_label(id);
    }
    registry
        .get(item.command()?)
        .map(|desc| crate::i18n::command(desc.label).into_owned())
}

fn activate(item: &ToolbarItem, overflow: bool) -> Option<Message> {
    if let ToolbarItem::Extension(id) = item {
        return Some(toolbar_message(ToolbarMessage::OpenExtension(id.clone())));
    }
    let command = item.command()?;
    Some(if overflow {
        toolbar_message(ToolbarMessage::RunFromOverflow(command))
    } else {
        Message::ExecuteCommand(command)
    })
}

fn toolbar_message(message: ToolbarMessage) -> Message {
    Message::Toolbar(message)
}

pub fn toolbar<'a>(
    state: &'a Toolbar,
    registry: &CommandRegistry,
    ctx: &CommandContext,
    (side_panel_open, extensions, azur): (bool, &Registry, bool),
    selection: &SidebarSelection,
    move_menu: Option<&'a MoveMenu>,
    category_menu: Option<&'a CategoryMenu>,
) -> Element<'a, Message> {
    let hanging = move_menu
        .map(HangingMenu::Move)
        .or(category_menu.map(HangingMenu::Categorize));
    let buttons = resolve(state, registry, ctx, extensions);
    let shortcuts = extension_shortcuts(state, extensions, false);
    let labels = if state.layout.labels == LabelMode::Adaptive {
        LabelMode::Always
    } else {
        state.layout.labels
    };
    let bar = responsive(move |size| {
        if state.customizing {
            editable_bar(state, &buttons, labels, size)
        } else {
            live_bar(state, &buttons, labels, size, hanging, azur, &shortcuts)
        }
    })
    .height(Length::Shrink);

    let mut content = if azur {
        row![]
    } else {
        row![
            widgets::primary_icon_button(
                icon::pencil(),
                t!("main.ribbon.new_mail"),
                Message::Compose
            ),
            Space::new().width(SPACE_XS),
        ]
    }
    .spacing(SPACE_XXS)
    .align_y(Alignment::Center);
    if super::shows_not_junk(selection, state.customizing) {
        content = content.push(not_junk_button(registry, ctx, labels));
    }
    content = content.push(bar);
    let content = content.push(side_panel_toggle(side_panel_open));

    let mut ribbon = anchored_overlay(
        container(content)
            .padding(Padding::from([SPACE_XXS, SPACE_XS]))
            .width(Length::Fill)
            .height(if azur {
                Length::Fixed(AZUR_HEADER)
            } else {
                Length::Shrink
            })
            .align_y(Alignment::Center)
            .style(
                if azur {
                    theme::ContainerClass::Base
                } else {
                    theme::ContainerClass::Pane
                }
                .style(),
            ),
    )
    .on_right_press(|point| toolbar_message(ToolbarMessage::OpenBackgroundMenu(point)));
    if state.customizing {
        let catalog: Vec<_> = if state.extensions_tab {
            extensions
                .packages
                .keys()
                .filter_map(|id| {
                    Some((
                        ToolbarItem::Extension(id.clone()),
                        extensions.shortcut_label(id)?,
                    ))
                })
                .collect()
        } else {
            ToolbarItem::ALL
                .into_iter()
                .filter_map(|item| {
                    let label = catalog_label(registry, &item, extensions)?;
                    Some((item, label))
                })
                .collect()
        };
        ribbon = ribbon
            .popup(customize_panel(state, &catalog))
            .popup_width(TOOLBAR_CUSTOMIZE_WIDTH);
    } else if let Some(ToolbarMenu::Background(point)) = state.menu {
        ribbon = ribbon
            .popup(menu_card(vec![customize_entry()]))
            .anchor_point(point)
            .popup_width(TOOLBAR_MENU_WIDTH)
            .on_dismiss(toolbar_message(ToolbarMessage::CloseMenu));
    }

    let dragged = state
        .drag
        .as_ref()
        .filter(|drag| drag.moved)
        .and_then(|drag| {
            let item = match &drag.source {
                DragSource::Bar(index) => state.layout.items.get(*index)?,
                DragSource::Catalog(item) => item,
            };
            Some((
                item,
                catalog_label(registry, item, extensions)?,
                drag.cursor?,
            ))
        });
    match dragged {
        Some((item, label, cursor)) => anchored_overlay(ribbon)
            .popup(drag_ghost(item, &label, labels))
            .anchor_point(cursor + Vector::new(SPACE_SM, SPACE_SM))
            .into(),
        None => ribbon.into(),
    }
}

/// Keep the action group centered in the ribbon while the add-ins fit.
/// On smaller windows, reclaim the left inset before dropping labels.
pub fn compose_toolbar<'a>(
    toolbar: &'a Toolbar,
    extensions: &Registry,
    panel_open: bool,
    id: iced::window::Id,
    draft: &'a crate::pop_out::compose::ComposeState,
) -> Element<'a, Message> {
    let shortcuts = extension_shortcuts(toolbar, extensions, true);
    let expanded = shortcuts
        .iter()
        .map(|(_, label)| button_width(label, LabelMode::Always) + SPACE_XXS)
        .sum::<f32>();
    let controls = responsive(move |size| -> Element<'_, Message> {
        let compact = expanded + COMPOSE_FOOTER_ALL_LABELS + AZUR_BAR_BUTTON > size.width;
        let mut right = row![].align_y(Alignment::Center).spacing(SPACE_XXS);
        if compact && !shortcuts.is_empty() {
            right = right.push(extension_menu(toolbar, &shortcuts));
        } else {
            for (item, label) in &shortcuts {
                right = right.push(
                    button(button_face(item.icon(), label, LabelMode::Always, true))
                        .padding(PAD_ICON_BTN)
                        .style(theme::ButtonClass::Action.style())
                        .on_press_maybe(activate(item, false)),
                );
            }
        }
        let side = AZUR_BAR_BUTTON
            + if compact {
                if shortcuts.is_empty() {
                    SPACE_0
                } else {
                    more_button_width() + ICON_SM + SPACE_XS
                }
            } else {
                expanded
            };
        let left = (size.width - side - COMPOSE_FOOTER_ALL_LABELS).clamp(SPACE_0, side);
        row![
            Space::new().width(left),
            crate::pop_out::compose::compose_actions(id, draft, true),
            container(right.push(side_panel_toggle(panel_open)))
                .width(side)
                .align_x(Alignment::End)
        ]
        .align_y(Alignment::Center)
        .into()
    })
    .height(Length::Shrink);
    let ribbon: Element<'_, Message> = container(controls)
        .padding([SPACE_XXS, SPACE_XS])
        .width(Length::Fill)
        .height(AZUR_HEADER)
        .align_y(Alignment::Center)
        .style(theme::ContainerClass::Base.style())
        .into();
    // The editor's modal covers the pane, but the ribbon now lives outside it.
    if draft.has_open_dialog() {
        let blocker = crate::ui::modal_overlay::blocking_mouse_area(
            container(Space::new())
                .width(Length::Fill)
                .height(AZUR_HEADER)
                .style(theme::ContainerClass::ModalBackdrop.style())
                .into(),
            Message::Noop,
        );
        iced::widget::stack![ribbon.map(|_| Message::Noop), blocker].into()
    } else {
        ribbon
    }
}

/// The button that sends the selected mail back to the Inbox, shown ahead
/// of the user's own buttons while the Junk folder is open, as Outlook
/// does. It is not part of the saved layout, so it cannot be moved away.
fn not_junk_button<'a>(
    registry: &CommandRegistry,
    ctx: &CommandContext,
    labels: LabelMode,
) -> Element<'a, Message> {
    let available = registry
        .get(CommandId::EmailSpam)
        .is_some_and(|desc| (desc.is_available)(ctx));
    let label = t!("main.row_menu.not_junk");
    button(button_face(icon::inbox(), &label, labels, available))
        .on_press_maybe(available.then_some(Message::ExecuteCommand(CommandId::EmailSpam)))
        .padding(PAD_ICON_BTN)
        .style(theme::ButtonClass::Action.style())
        .into()
}

/// The fixed button at the right end that opens and closes the side panel.
fn side_panel_toggle<'a>(open: bool) -> Element<'a, Message> {
    let ico = if open {
        icon::panel_right_close()
    } else {
        icon::panel_right_open()
    };
    widgets::nav_icon_button(ico, open, Message::SidePanel(SidePanelMessage::Toggle))
}

// ── Live bar ────────────────────────────────────────────

/// The menu open under a bar button: Move's folders or Categorize's
/// categories.
#[derive(Clone, Copy)]
enum HangingMenu<'a> {
    Move(&'a MoveMenu),
    Categorize(&'a CategoryMenu),
}

impl<'a> HangingMenu<'a> {
    /// The button it hangs under.
    fn item(self) -> ToolbarItem {
        match self {
            Self::Move(_) => ToolbarItem::Move,
            Self::Categorize(_) => ToolbarItem::Categorize,
        }
    }

    fn attach(self, slot: AnchoredOverlay<'a, Message>) -> AnchoredOverlay<'a, Message> {
        match self {
            Self::Move(menu) => slot
                .popup(menu.view())
                .popup_width(MOVE_MENU_WIDTH)
                .on_dismiss(Message::MoveMenu(MoveMenuMessage::Close)),
            Self::Categorize(menu) => slot
                .popup(menu.view())
                .popup_width(TOOLBAR_MENU_WIDTH)
                .on_dismiss(Message::CategoryMenu(CategoryMenuMessage::Close)),
        }
    }
}

// Manually placed shortcuts keep their saved positions. The signature editor lives in Settings.
fn extension_shortcuts(
    state: &Toolbar,
    extensions: &Registry,
    composing: bool,
) -> Vec<(ToolbarItem, String)> {
    use crate::extension_store::{SIGNATURES, TEMPLATES};
    let mut shortcuts = extensions
        .packages
        .keys()
        .filter_map(|id| {
            let item = ToolbarItem::Extension(id.clone());
            if id == SIGNATURES
                || (!composing && state.layout.items.contains(&item))
                || (id == TEMPLATES && !extensions.compose)
            {
                return None;
            }
            Some((item, extensions.shortcut_label(id)?))
        })
        .collect::<Vec<_>>();
    shortcuts
        .sort_by_key(|(item, _)| !matches!(item,ToolbarItem::Extension(id) if id == TEMPLATES));
    shortcuts
}

fn extension_menu<'a>(
    state: &Toolbar,
    shortcuts: &[(ToolbarItem, String)],
) -> Element<'a, Message> {
    let trigger = button(
        row![
            icon::puzzle().size(ICON_MD),
            icon::chevron_down().size(ICON_SM)
        ]
        .spacing(SPACE_XXS)
        .align_y(Alignment::Center),
    )
    .on_press(toolbar_message(ToolbarMessage::ToggleExtensions))
    .padding(PAD_ICON_BTN)
    .style(theme::ButtonClass::Action.style());
    if !matches!(state.menu, Some(ToolbarMenu::Extensions)) {
        return trigger.into();
    }
    let entries: Vec<_> = shortcuts
        .iter()
        .map(|(item, label)| menu_row(item.icon(), label.clone(), activate(item, true)))
        .collect();
    anchored_overlay(trigger)
        .popup(
            container(
                scrollable(column(entries).spacing(SPACE_XXXS)).height(Length::Shrink.max(330.)),
            )
            .padding(PAD_DROPDOWN)
            .style(theme::ContainerClass::SelectMenu.style()),
        )
        .position(AnchorPosition::BelowRight)
        .popup_width(TOOLBAR_MENU_WIDTH)
        .on_dismiss(toolbar_message(ToolbarMessage::CloseMenu))
        .into()
}

fn extension_width(widths: &[f32], remaining: f32, menu_width: f32) -> (f32, bool) {
    if widths.is_empty() {
        return (0., false);
    }
    let expanded = widths.iter().sum::<f32>();
    if expanded <= remaining {
        (expanded, false)
    } else {
        (menu_width, true)
    }
}

/// The buttons that fit, then "…" with the rest, the add-ins and
/// "Customize toolbar". An open menu hangs under its own button, or under
/// "…" when that button is not on the bar.
fn live_bar<'a>(
    state: &'a Toolbar,
    buttons: &[Resolved],
    labels: LabelMode,
    size: Size,
    hanging: Option<HangingMenu<'a>>,
    azur: bool,
    shortcuts: &[(ToolbarItem, String)],
) -> Element<'a, Message> {
    let labels_at = |index: usize| {
        if azur && state.layout.labels == LabelMode::Adaptive && index >= 5 {
            LabelMode::Never
        } else {
            labels
        }
    };
    let room = size.width
        - more_button_width()
        - SPACE_XXS
        - if shortcuts.is_empty() { 0. } else { SPACE_XXS };
    let widths = buttons
        .iter()
        .enumerate()
        .map(|(i, row)| button_width(&row.label, labels_at(i)) + if i > 0 { SPACE_XXS } else { 0. })
        .collect::<Vec<_>>();
    let shortcut_widths = shortcuts
        .iter()
        .map(|(_, label)| button_width(label, LabelMode::Always) + SPACE_XXS)
        .collect::<Vec<_>>();
    let menu_width = more_button_width() + ICON_SM + 2. * SPACE_XXS;
    let (reserved, compact) = extension_width(
        &shortcut_widths,
        room - widths.iter().sum::<f32>(),
        menu_width,
    );
    let mut free = room - reserved;
    let shown = widths
        .iter()
        .take_while(|width| {
            free -= **width;
            free >= 0.
        })
        .count();

    let owner_shown = hanging.is_some_and(|menu| {
        buttons[..shown]
            .iter()
            .any(|resolved| resolved.item == menu.item())
    });
    let mut bar = row![].spacing(SPACE_XXS).align_y(Alignment::Center);
    for (slot, resolved) in buttons[..shown].iter().enumerate() {
        let menu = hanging.filter(|menu| resolved.item == menu.item());
        bar = bar.push(bar_button(state, resolved, labels_at(slot), menu));
    }
    if !shortcuts.is_empty() {
        bar = bar.push(Space::new().width(Length::Fill));
        if compact {
            bar = bar.push(extension_menu(state, shortcuts));
        } else {
            for (item, label) in shortcuts {
                bar = bar.push(
                    button(button_face(item.icon(), label, LabelMode::Always, true))
                        .padding(PAD_ICON_BTN)
                        .style(theme::ButtonClass::Action.style())
                        .on_press_maybe(activate(item, false)),
                );
            }
        }
    }
    let menu = hanging.filter(|_| !owner_shown);
    bar.push(more_button(state, &buttons[shown..], menu)).into()
}

fn bar_button<'a>(
    state: &'a Toolbar,
    resolved: &Resolved,
    labels: LabelMode,
    hanging: Option<HangingMenu<'a>>,
) -> Element<'a, Message> {
    let mut face = button(button_face(
        resolved.item.icon(),
        &resolved.label,
        labels,
        resolved.available,
    ))
    .padding(PAD_ICON_BTN)
    .style(theme::ButtonClass::Action.style());
    if resolved.available {
        face = face.on_press_maybe(activate(&resolved.item, false));
    }
    let face: Element<'a, Message> = face.into();

    let index = resolved.index;
    let mut slot = anchored_overlay(face).on_right_press_offset(move |offset| {
        toolbar_message(ToolbarMessage::OpenItemMenu { index, offset })
    });
    if let Some(ToolbarMenu::Item {
        index: open,
        offset,
    }) = state.menu
        && open == index
    {
        slot = slot
            .popup(menu_card(vec![
                menu_row(
                    icon::trash(),
                    t!("main.toolbar.remove").into_owned(),
                    Some(toolbar_message(ToolbarMessage::Remove(index))),
                ),
                customize_entry(),
            ]))
            .anchor_offset(offset)
            .popup_width(TOOLBAR_MENU_WIDTH)
            .on_dismiss(toolbar_message(ToolbarMessage::CloseMenu));
    } else if let Some(menu) = hanging {
        slot = menu.attach(slot);
    }
    slot.into()
}

fn more_button<'a>(
    state: &'a Toolbar,
    hidden: &[Resolved],
    hanging: Option<HangingMenu<'a>>,
) -> Element<'a, Message> {
    let face = button(icon::ellipsis().size(ICON_MD).style(text::secondary))
        .on_press(toolbar_message(ToolbarMessage::ToggleOverflow))
        .padding(PAD_ICON_BTN)
        .style(theme::ButtonClass::Action.style());
    if let Some(menu) = hanging {
        return menu
            .attach(anchored_overlay(face))
            .position(AnchorPosition::BelowRight)
            .into();
    }
    if !state.overflow_open {
        return face.into();
    }
    let mut entries: Vec<Element<'a, Message>> = hidden
        .iter()
        .map(|resolved| {
            menu_row(
                resolved.item.icon(),
                resolved.label.clone(),
                if resolved.available {
                    activate(&resolved.item, true)
                } else {
                    None
                },
            )
        })
        .collect();
    if !entries.is_empty() {
        entries.push(widgets::divider());
    }
    entries.push(customize_entry());
    anchored_overlay(face)
        .popup(menu_card(entries))
        .position(AnchorPosition::BelowRight)
        .popup_width(TOOLBAR_MENU_WIDTH)
        .on_dismiss(toolbar_message(ToolbarMessage::CloseOverflow))
        .into()
}

// ── Editable bar ────────────────────────────────────────

/// Every button as a drag handle, each one a drop slot, then an end slot
/// for appending. Scrolls sideways when the buttons don't all fit.
fn editable_bar<'a>(
    state: &'a Toolbar,
    buttons: &[Resolved],
    labels: LabelMode,
    size: Size,
) -> Element<'a, Message> {
    let drag = state.drag.as_ref().filter(|drag| drag.moved);
    let now = std::time::Instant::now();
    // The gap is as wide as the button it makes room for, so the bar keeps
    // its length while a button travels along it.
    let gap_width = drag.map_or(0.0, |drag| {
        let width = match drag.source {
            DragSource::Bar(from) => buttons
                .iter()
                .find(|resolved| resolved.index == from)
                .map(|resolved| button_width(&resolved.label, labels)),
            DragSource::Catalog(_) => None,
        };
        width.unwrap_or(TOOLBAR_DROP_GAP) + SPACE_XXS
    });

    let mut bar = row![].spacing(SPACE_XXS).align_y(Alignment::Center);
    let mut total = 0.0;
    for resolved in buttons {
        let index = resolved.index;
        total += button_width(&resolved.label, labels) + SPACE_XXS;
        let dragged = drag.is_some_and(|drag| drag.source == DragSource::Bar(index));
        // Where the dragged button would land, a gap slides open and this
        // button and the ones after it slide right; the gap left behind
        // slides shut. The gap is part of the same drop slot: the pointer,
        // now over the gap, has not left the slot, so the gap does not
        // close under it.
        let open = drag.map_or(0.0, |drag| drag.gap(DropTarget::Before(index), now));
        let gap = Space::new()
            .width(gap_width * open)
            .height(TOOLBAR_SLOT_HEIGHT);
        // The button being dragged is the one under the pointer: its place
        // in the bar is only the gap it left.
        let slot: Element<'a, Message> = if dragged {
            gap.into()
        } else {
            let face = container(button_face(
                resolved.item.icon(),
                &resolved.label,
                labels,
                true,
            ))
            .padding(PAD_ICON_BTN);
            row![gap, face].align_y(Alignment::Center).into()
        };
        bar = bar.push(
            drop_slot(slot, DropTarget::Before(index)).on_press(toolbar_message(
                ToolbarMessage::DragStart(DragSource::Bar(index)),
            )),
        );
    }

    let overflows = total + TOOLBAR_END_SLOT_WIDTH > size.width;
    // The end of the bar is free space already: a button dropped there
    // needs no gap, and no frame to say so.
    let end = container(Space::new())
        .width(if overflows {
            Length::Fixed(TOOLBAR_END_SLOT_WIDTH)
        } else {
            Length::Fill
        })
        .height(TOOLBAR_SLOT_HEIGHT);
    bar = bar.push(drop_slot(end, DropTarget::End));

    if overflows {
        scrollable(bar)
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::new()
                    .width(TOOLBAR_SCROLLBAR_WIDTH)
                    .scroller_width(TOOLBAR_SCROLLBAR_WIDTH)
                    .spacing(SCROLLBAR_SPACING),
            ))
            .width(Length::Fill)
            .into()
    } else {
        bar.width(Length::Fill).into()
    }
}

/// Reports the pointer entering and leaving a drop slot, and the drop.
fn drop_slot<'a>(
    content: impl Into<Element<'a, Message>>,
    target: DropTarget,
) -> iced::widget::MouseArea<'a, Message> {
    mouse_area(content)
        .on_enter(toolbar_message(ToolbarMessage::DragOver(target)))
        .on_exit(toolbar_message(ToolbarMessage::DragLeave(target)))
        .on_release(toolbar_message(ToolbarMessage::DragEnd))
        .interaction(mouse::Interaction::Grab)
}

// ── Customize panel ─────────────────────────────────────

fn customize_panel<'a>(
    state: &'a Toolbar,
    catalog: &[(ToolbarItem, String)],
) -> Element<'a, Message> {
    let mut grid = column![].spacing(SPACE_XXS);
    for chunk in catalog.chunks(TOOLBAR_CUSTOMIZE_COLUMNS) {
        let mut line = row![].spacing(SPACE_XXS);
        for (item, label) in chunk {
            line = line.push(catalog_tile(item.clone(), label.clone()));
        }
        for _ in chunk.len()..TOOLBAR_CUSTOMIZE_COLUMNS {
            line = line.push(Space::new().width(Length::Fill));
        }
        grid = grid.push(line);
    }

    if state.extensions_tab && catalog.is_empty() {
        grid = grid.push(
            text(t!("ext.no_shortcuts"))
                .size(TEXT_MD)
                .style(text::secondary),
        );
    }
    let tab = |label: String, selected: bool| {
        button(text(label).size(TEXT_MD).font(crate::font::text_semibold()))
            .on_press(toolbar_message(ToolbarMessage::SelectExtensions(selected)))
            .padding(PAD_BUTTON)
            .style(
                theme::ButtonClass::Nav {
                    active: state.extensions_tab == selected,
                }
                .style(),
            )
    };
    let mut tabs = row![
        tab(t!("main.toolbar.mail_options").into_owned(), false),
        tab(t!("ext.title").into_owned(), true),
    ]
    .spacing(SPACE_XXS)
    .align_y(Alignment::Center);
    if state.extensions_tab {
        tabs = tabs.push(Space::new().width(Length::Fill)).push(
            button(text(t!("ext.library")).size(TEXT_MD))
                .on_press(Message::SidePanel(SidePanelMessage::Manage))
                .padding(PAD_BUTTON)
                .style(theme::ButtonClass::Action.style()),
        );
    }

    let always = state.layout.labels == LabelMode::Always;
    let footer = row![
        button(text(t!("main.toolbar.reset")).size(TEXT_MD))
            .on_press(toolbar_message(ToolbarMessage::Reset))
            .padding(PAD_BUTTON)
            .style(theme::ButtonClass::Secondary.style()),
        checkbox(always)
            .on_toggle(|on| {
                toolbar_message(ToolbarMessage::SetLabels(if on {
                    LabelMode::Always
                } else {
                    LabelMode::Never
                }))
            })
            .size(RADIO_SIZE),
        text(t!("main.toolbar.show_labels"))
            .size(TEXT_MD)
            .style(text::base),
        Space::new().width(Length::Fill),
        button(text(t!("main.toolbar.done")).size(TEXT_MD))
            .on_press(toolbar_message(ToolbarMessage::Done))
            .padding(PAD_BUTTON)
            .style(theme::ButtonClass::Primary.style()),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);

    container(
        column![
            text(t!("main.toolbar.customize_hint"))
                .size(TEXT_LG)
                .style(text::base),
            tabs,
            scrollable(grid)
                .spacing(SCROLLBAR_SPACING)
                .height(Length::Fit.max(TOOLBAR_CATALOG_HEIGHT)),
            widgets::divider(),
            footer,
        ]
        .spacing(SPACE_SM),
    )
    .padding(SPACE_MD)
    .width(Length::Fill)
    .style(theme::ContainerClass::SelectMenu.style())
    .into()
}

fn catalog_tile<'a>(item: ToolbarItem, label: String) -> Element<'a, Message> {
    mouse_area(
        container(
            row![
                item.icon().size(ICON_MD).style(text::secondary),
                text(label).size(TEXT_MD).style(text::base),
            ]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center),
        )
        .padding(PAD_NAV_ITEM)
        .width(Length::Fill),
    )
    .on_press(toolbar_message(ToolbarMessage::DragStart(
        DragSource::Catalog(item),
    )))
    .on_release(toolbar_message(ToolbarMessage::DragEnd))
    .interaction(mouse::Interaction::Grab)
    .into()
}

fn drag_ghost<'a>(item: &ToolbarItem, label: &str, labels: LabelMode) -> Element<'a, Message> {
    container(button_face(item.icon(), label, labels, true))
        .padding(PAD_ICON_BTN)
        .style(theme::ContainerClass::SelectMenu.style())
        .into()
}

// ── Shared pieces ───────────────────────────────────────

fn button_face<'a>(
    glyph: iced::widget::Text<'a>,
    label: &str,
    labels: LabelMode,
    available: bool,
) -> Element<'a, Message> {
    let style: fn(&iced::Theme) -> text::Style = if available {
        |theme| {
            if theme::azur::active(theme) {
                theme::TextClass::Muted.style()(theme)
            } else {
                text::secondary(theme)
            }
        }
    } else {
        theme::TextClass::Tertiary.style()
    };
    let mut face = row![glyph.size(ICON_MD).style(style)]
        .spacing(SPACE_XXS)
        .align_y(Alignment::Center);
    if labels == LabelMode::Always {
        face = face.push(text(label.to_owned()).size(TEXT_SM).style(style));
    }
    face.into()
}

fn customize_entry<'a>() -> Element<'a, Message> {
    menu_row(
        icon::settings(),
        t!("main.toolbar.customize").into_owned(),
        Some(toolbar_message(ToolbarMessage::Customize)),
    )
}

fn menu_card<'a>(entries: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    container(column(entries).spacing(SPACE_XXXS))
        .padding(PAD_DROPDOWN)
        .style(theme::ContainerClass::SelectMenu.style())
        .into()
}

fn menu_row<'a>(
    glyph: iced::widget::Text<'a>,
    label: String,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    let style: fn(&iced::Theme) -> text::Style = if on_press.is_some() {
        text::base
    } else {
        theme::TextClass::Tertiary.style()
    };
    button(
        container(
            row![
                glyph.size(ICON_MD).style(style),
                text(label).size(TEXT_MD).style(style),
            ]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Alignment::Center),
    )
    .on_press_maybe(on_press)
    .padding(ROW_MENU_ITEM_PADDING)
    .height(ROW_MENU_ITEM_HEIGHT)
    .width(Length::Fill)
    .style(theme::ButtonClass::Dropdown { selected: false }.style())
    .into()
}

// ── Measuring ───────────────────────────────────────────

fn measure(content: &str, size: f32, font: iced::Font) -> f32 {
    use iced::advanced::text::{
        Alignment, Ellipsis, LineHeight, Paragraph as ParagraphTrait, Shaping, Wrapping,
    };
    type IcedParagraph = <iced::Renderer as iced::advanced::text::Renderer>::Paragraph;

    IcedParagraph::with_text(iced::advanced::text::Text {
        content,
        bounds: Size::new(f32::INFINITY, f32::INFINITY),
        size: iced::Pixels(size),
        line_height: LineHeight::default(),
        font,
        align_x: Alignment::Left,
        align_y: iced::alignment::Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::None,
        ellipsis: Ellipsis::None,
        hint_factor: None,
    })
    .min_bounds()
    .width
}

/// Width of a bar button as laid out by [`bar_button`].
fn button_width(label: &str, labels: LabelMode) -> f32 {
    let glyph = ICON_MD;
    let name = match labels {
        LabelMode::Always | LabelMode::Adaptive => {
            SPACE_XXS + measure(label, TEXT_SM, crate::font::text())
        }
        LabelMode::Never => 0.0,
    };
    PAD_ICON_BTN.left + glyph + name + PAD_ICON_BTN.right + TOOLBAR_MEASURE_SLACK
}

fn more_button_width() -> f32 {
    PAD_ICON_BTN.left + ICON_MD + PAD_ICON_BTN.right + TOOLBAR_MEASURE_SLACK
}

#[cfg(test)]
mod extension_tests {
    use super::*;
    #[test]
    fn extensions_collapse_together_without_reserving_an_empty_menu() {
        assert_eq!(extension_width(&[], 0., 34.), (0., false));
        assert_eq!(extension_width(&[70., 85.], 155., 34.), (155., false));
        assert_eq!(extension_width(&[70., 85.], 154., 34.), (34., true));
        assert_eq!(extension_width(&[70.], -15., 34.), (34., true));
    }
    #[test]
    fn only_one_menu_is_open_and_picking_an_extension_closes_it() {
        let mut toolbar = Toolbar::default();
        toolbar.update(ToolbarMessage::ToggleOverflow);
        toolbar.update(ToolbarMessage::ToggleExtensions);
        assert!(!toolbar.overflow_open);
        assert_eq!(toolbar.menu, Some(ToolbarMenu::Extensions));
        toolbar.update(ToolbarMessage::OpenExtension(
            crate::extension_store::TEMPLATES.into(),
        ));
        assert!(toolbar.menu.is_none());
        toolbar.update(ToolbarMessage::ToggleExtensions);
        assert!(toolbar.escape());
        assert!(toolbar.menu.is_none());
    }
}
