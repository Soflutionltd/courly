use std::sync::LazyLock;

use iced::widget::{button, column, container, row, svg, text};
use iced::{Alignment, Element, Length};
use rust_i18n::t;
use types::ImportanceLevel::{self, High, Low};

use crate::icon;
use crate::ui::{
    anchored_overlay::{AnchorPosition, anchored_overlay},
    layout::*,
    theme::{self, ButtonClass, ContainerClass},
};

static HIGH: LazyLock<svg::Handle> = LazyLock::new(|| {
    svg::Handle::from_memory(include_bytes!(
        "../../../../../assets/icons/fluent/ic_fluent_important_16_regular.svg"
    ))
});
static LOW: LazyLock<svg::Handle> = LazyLock::new(|| {
    svg::Handle::from_memory(include_bytes!(
        "../../../../../assets/icons/fluent/ic_fluent_arrow_down_16_regular.svg"
    ))
});
static CHECK: LazyLock<svg::Handle> = LazyLock::new(|| {
    svg::Handle::from_memory(include_bytes!(
        "../../../../../assets/icons/fluent/ic_fluent_checkmark_16_regular.svg"
    ))
});

fn mark<M: 'static>(level: Option<ImportanceLevel>) -> Element<'static, M> {
    let handle = match level {
        Some(High) => &*HIGH,
        Some(Low) => &*LOW,
        None => &*CHECK,
    };
    svg(handle.clone())
        .width(ICON_IMPORTANCE)
        .height(ICON_IMPORTANCE)
        .style(move |theme: &iced::Theme, _| svg::Style {
            color: Some(match level {
                Some(level) => theme::importance_color(theme, level),
                None => theme.palette().background.base.text,
            }),
        })
        .into()
}

fn label(level: Option<ImportanceLevel>) -> String {
    match level {
        Some(High) => t!("compose.priority.high"),
        None => t!("compose.priority.normal"),
        Some(Low) => t!("compose.priority.low"),
    }
    .into_owned()
}

pub(crate) fn importance_picker<M: Clone + 'static>(
    selected: Option<ImportanceLevel>,
    open: bool,
    toggle: impl Fn(bool) -> M,
    choose: impl Fn(Option<ImportanceLevel>) -> M,
) -> Element<'static, M> {
    let caption = if selected.is_some() {
        label(selected)
    } else {
        t!("compose.priority").into_owned()
    };
    let mut content = row![];
    if selected.is_some() {
        content = content.push(mark(selected));
    }
    let trigger = button(
        content
            .push(text(caption).size(TEXT_SM))
            .push(icon::chevron_down().size(ICON_SM))
            .spacing(SPACE_XXS)
            .align_y(Alignment::Center),
    )
    .padding(SPACE_XS)
    .style(ButtonClass::Ghost.style())
    .on_press(toggle(true));

    let overlay = anchored_overlay(trigger);
    if !open {
        return overlay.into();
    }
    let mut menu = column![].spacing(SPACE_XXXS);
    for level in [Some(High), None, Some(Low)] {
        let current = selected == level;
        let mut item = row![].spacing(SPACE_XS).align_y(Alignment::Center);
        if level.is_some() || current {
            item = item.push(mark(level));
        } else {
            item = item.push(iced::widget::Space::new().width(ICON_IMPORTANCE));
        }
        item = item.push(
            text(label(level))
                .size(TEXT_LG)
                .style(text::base)
                .width(Length::Fill),
        );
        if current && level.is_some() {
            item = item.push(mark(None));
        }
        menu = menu.push(
            button(item)
                .padding(PAD_NAV_ITEM_COMPACT)
                .width(Length::Fill)
                .height(DROPDOWN_ITEM_HEIGHT)
                .style(ButtonClass::Dropdown { selected: current }.style())
                .on_press(choose(level)),
        );
    }
    overlay
        .position(AnchorPosition::BelowRight)
        .popup_width(SELECT_MIN_WIDTH)
        .popup(
            container(menu)
                .padding(SPACE_XXS)
                .style(ContainerClass::SelectMenu.style()),
        )
        .on_dismiss(toggle(false))
        .into()
}
