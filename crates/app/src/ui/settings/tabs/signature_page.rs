use super::signatures::signature_body;
use crate::icon;
use crate::ui::settings::{SettingsMessage as Msg, SignatureCommand as Command};
use crate::ui::{
    layout::*,
    settings::{row_widgets::*, types::*},
    theme, widgets,
};
use iced::{
    Alignment, Element, Length,
    widget::{Space, button, column, container, row, scrollable, text, text_editor, text_input},
};
use rust_i18n::t;

fn action<'a>(label: impl text::IntoFragment<'a>, message: Msg) -> Element<'a, Msg> {
    button(text(label).size(TEXT_MD))
        .style(theme::ButtonClass::Action.style())
        .padding([6, 9])
        .on_press(message)
        .into()
}
fn default_choice(state: &Settings, reply: bool) -> RowBuilder<'_> {
    let field = if reply {
        SelectField::ReplyDefault
    } else {
        SelectField::NewDefault
    };
    let account = &state.signature_page.account;
    let signatures = state.signatures.iter().filter(|s| &s.account_id == account);
    let inherited = reply && signatures.clone().any(|s| s.is_default);
    let empty = if inherited {
        tr(t!("settings.prefs.inherit"))
    } else {
        tr(t!("settings.prefs.none"))
    };
    let label = if reply {
        tr(t!("settings.signatures.default_replies"))
    } else {
        tr(t!("settings.signatures.default_new_messages"))
    };
    let mut options = vec![widgets::SelectOption {
        value: String::new(),
        label: empty,
        icon: None,
    }];
    let mut selected = "";
    for sig in signatures {
        if if reply {
            sig.is_reply_default
        } else {
            sig.is_default
        } {
            selected = sig.id.as_str();
        }
        options.push(widgets::SelectOption {
            value: sig.id.clone(),
            label: &sig.name,
            icon: None,
        });
    }
    let toggle = Msg::ToggleSelect(field);
    let menu = widgets::select_with_icons(
        options,
        Some(selected),
        state.open_select == Some(field),
        !state.signature_page.saving,
        empty,
        toggle.clone(),
        move |id| {
            Msg::SignaturePage(Command::Default {
                account: account.clone(),
                reply,
                id,
            })
        },
    );
    setting_row(label, menu, toggle)
}
fn mailbox(state: &Settings) -> RowBuilder<'_> {
    let active = state.signature_account();
    let options = state
        .managed_accounts
        .iter()
        .map(|a| widgets::SelectOption {
            value: a.id.clone(),
            label: &a.email,
            icon: a
                .account_color
                .as_deref()
                .map(|hex| widgets::SelectIcon::ColorDot(theme::hex_to_color(hex))),
        })
        .collect();
    let field = SelectField::SignatureMailbox;
    let toggle = Msg::ToggleSelect(field);
    let menu = widgets::select_with_icons(
        options,
        active.map(|a| a.id.as_str()),
        state.open_select == Some(field),
        true,
        tr(t!("settings.signatures.choose_account")),
        toggle.clone(),
        |id| Msg::SignaturePage(Command::Account(id)),
    );
    setting_row(
        active
            .and_then(|a| a.account_name.as_deref().or(a.display_name.as_deref()))
            .unwrap_or(tr(t!("settings.signatures.account"))),
        menu,
        toggle,
    )
}
pub(super) fn signatures_tab(state: &Settings) -> Element<'_, Msg> {
    let page = &state.signature_page;
    let Some(account) = state.signature_account() else {
        return section(
            tr(t!("settings.signatures.title")),
            vec![action_row(
                tr(t!("settings.signatures.no_accounts")),
                Some(tr(t!("settings.tabs.accounts"))),
                None,
                ActionKind::InApp,
                Msg::SelectTab(Tab::Accounts),
            )],
        );
    };
    let studio = state
        .extensions
        .shortcut_label(crate::extension_store::SIGNATURES)
        .is_some();
    let create = button(
        row![
            icon::plus().size(ICON_MD),
            text(t!("settings.signatures.new_title")).size(TEXT_MD)
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    )
    .style(theme::ButtonClass::Primary.style())
    .padding([8, 12])
    .on_press(Msg::SignaturePage(Command::Choose));
    let mut panel = column![
        row![
            text(t!("settings.signatures.title"))
                .size(TEXT_HEADING)
                .font(iced::Font {
                    weight: iced::font::Weight::Bold,
                    ..crate::font::text()
                }),
            Space::new().width(Length::Fill),
            action(t!("settings.tabs.sync"), Msg::SelectTab(Tab::Sync)),
            create
        ]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center),
        section_untitled(vec![mailbox(state)])
    ]
    .spacing(SPACE_MD)
    .width(Length::Fill.max(1100.));
    if page.choosing || state.signature_editor.is_none() && !page.saving {
        let generator = if studio {
            Msg::SignatureStudio(None)
        } else {
            Msg::SelectTab(Tab::Extensions)
        };
        panel = panel.push(section(
            tr(t!("settings.signatures.new_title")),
            vec![
                action_row(
                    tr(t!("settings.prefs.paste")),
                    Some("⌘V"),
                    Some(icon::edit()),
                    ActionKind::InApp,
                    Msg::SignatureCreate,
                ),
                action_row(
                    tr(t!("settings.prefs.studio")),
                    (!studio).then(|| tr(t!("ext.title"))),
                    Some(icon::layout_template()),
                    ActionKind::InApp,
                    generator,
                ),
                action_row(
                    tr(t!("settings.signatures.import_html")),
                    None,
                    Some(icon::download()),
                    ActionKind::InApp,
                    Msg::SignaturePage(Command::Import),
                ),
            ],
        ));
    }
    if page.saving || page.waiting {
        panel = panel.push(
            text(if page.saving {
                t!("settings.prefs.pending")
            } else {
                t!("settings.prefs.loading")
            })
            .size(TEXT_SM),
        );
    } else if let Some(notice) = &page.notice {
        panel = panel.push(text(notice).size(TEXT_MD));
    }
    let mut list = column![].spacing(SPACE_XXS).width(Length::Fill);
    let folder = |id: &str| {
        page.details
            .get(id)
            .map(|d| d.folder.as_str())
            .unwrap_or_default()
    };
    let mut entries: Vec<_> = state
        .signatures
        .iter()
        .filter(|s| s.account_id == account.id)
        .collect();
    entries.sort_by_key(|s| folder(&s.id));
    let mut group = "";
    for sig in entries {
        let name = folder(&sig.id);
        if name != group {
            group = name;
            list = list.push(
                row![icon::folder().size(ICON_MD), text(group).size(TEXT_MD)]
                    .spacing(SPACE_XS)
                    .align_y(Alignment::Center)
                    .padding(5),
            );
        }
        let selected = page.selected.as_ref() == Some(&sig.id);
        let note = match (sig.is_default, sig.is_reply_default) {
            (true, true) => Some(t!("settings.prefs.both").into_owned()),
            (true, false) => Some(t!("settings.signatures.badge_new_messages").into_owned()),
            (false, true) => Some(t!("settings.signatures.default_replies").into_owned()),
            _ => None,
        };
        let media: Element<'_, Msg> =
            if let Some(image) = page.details.get(&sig.id).and_then(|d| d.thumbnail.as_ref()) {
                iced::widget::image(image.clone())
                    .width(36)
                    .height(32)
                    .into()
            } else {
                icon::edit().size(ICON_MD).into()
            };
        let mut identity = column![
            text(&sig.name)
                .size(TEXT_MD)
                .wrapping(text::Wrapping::None)
                .ellipsis(text::Ellipsis::End)
        ]
        .width(Length::Fill)
        .spacing(3);
        if let Some(role) = note {
            identity = identity.push(text(role).size(TEXT_SM).style(text::secondary));
        }
        list = list.push(
            button(row![media, identity].spacing(9).align_y(Alignment::Center))
                .width(Length::Fill)
                .padding(10)
                .style(theme::ButtonClass::Nav { active: selected }.style())
                .on_press(Msg::SignatureEdit(sig.id.clone())),
        );
    }
    if let Some(editor) = &state.signature_editor {
        let mut content = column![].spacing(SPACE_SM).width(Length::Fill);
        let mut head = row![
            text_input(
                tr(t!("settings.signatures.name_placeholder")),
                editor.name.text()
            )
            .id("sig-name")
            .size(TEXT_LG)
            .padding(7)
            .on_input(Msg::SignatureEditorNameChanged)
            .width(Length::Fill)
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center);
        if studio && editor.signature_id.is_some() {
            head = head.push(action(
                t!("settings.prefs.open"),
                Msg::SignatureStudio(editor.signature_id.clone()),
            ));
        }
        head = head.push(iced::widget::tooltip(
            button(icon::ellipsis().size(ICON_MD))
                .style(theme::ButtonClass::Action.style())
                .on_press(Msg::SignaturePage(Command::More)),
            text(t!("settings.prefs.more")).size(TEXT_SM),
            iced::widget::tooltip::Position::Top,
        ));
        content = content.push(head);
        if page.more {
            let mut rows = vec![action_row(
                tr(t!("settings.signatures.import_html")),
                None,
                Some(icon::download()),
                ActionKind::InApp,
                Msg::SignatureEditorImportHtml,
            )];
            if let Some(id) = &editor.signature_id {
                rows.push(action_row(
                    tr(t!("settings.prefs.duplicate")),
                    None,
                    Some(icon::copy()),
                    ActionKind::InApp,
                    Msg::SignaturePage(Command::Duplicate),
                ));
                if studio {
                    rows.push(action_row(
                        tr(t!("settings.prefs.folder")),
                        None,
                        Some(icon::folder()),
                        ActionKind::InApp,
                        Msg::SignatureStudio(Some(id.clone())),
                    ));
                }
                rows.push(action_row(
                    tr(t!("settings.signatures.delete")),
                    None,
                    Some(icon::trash()),
                    ActionKind::Danger,
                    Msg::SignatureDelete(id.clone()),
                ));
            }
            content = content.push(section_untitled(rows));
        }
        if let Some(id) = &state.confirm_delete_signature {
            content = content.push(
                row![
                    text(t!("settings.signatures.delete_confirm"))
                        .size(TEXT_MD)
                        .style(text::danger),
                    action(
                        t!("settings.signatures.cancel"),
                        Msg::SignatureDeleteCancelled
                    ),
                    action(
                        t!("settings.signatures.confirm"),
                        Msg::SignatureDeleteConfirmed(id.clone())
                    )
                ]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
            );
        }
        let mode = if page.source.is_some() {
            t!("settings.prefs.visual")
        } else {
            t!("settings.prefs.source")
        };
        content = content.push(
            row![
                action(mode, Msg::SignaturePage(Command::Source)),
                Space::new().width(Length::Fill),
                iced::widget::tooltip(
                    button(icon::monitor().size(ICON_MD))
                        .style(
                            theme::ButtonClass::Nav {
                                active: !page.mobile
                            }
                            .style()
                        )
                        .on_press(Msg::SignaturePage(Command::Mobile(false))),
                    text(t!("settings.prefs.desktop")).size(TEXT_SM),
                    iced::widget::tooltip::Position::Top
                ),
                iced::widget::tooltip(
                    button(icon::smartphone().size(ICON_MD))
                        .style(
                            theme::ButtonClass::Nav {
                                active: page.mobile
                            }
                            .style()
                        )
                        .on_press(Msg::SignaturePage(Command::Mobile(true))),
                    text(t!("settings.prefs.mobile")).size(TEXT_SM),
                    iced::widget::tooltip::Position::Top
                ),
                action(t!("settings.prefs.copy"), Msg::SignaturePage(Command::Copy))
            ]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center),
        );
        let body: Element<'_, Msg> = if let Some(source) = &page.source {
            text_editor(source)
                .font(iced::Font::MONOSPACE)
                .size(TEXT_MD)
                .height(210)
                .on_action(|a| Msg::SignaturePage(Command::SourceEdit(a)))
                .into()
        } else {
            signature_body(editor)
        };
        content = content.push(
            container(container(body).width(if page.mobile {
                Length::Fill.max(375.)
            } else {
                Length::Fill
            }))
            .center_x(Length::Fill),
        );
        if editor.signature_id.is_none() && !editor.body_changed && page.source.is_none() {
            content = content.push(
                text(t!("settings.prefs.pasteHint"))
                    .size(TEXT_SM)
                    .style(text::secondary),
            );
        }
        if let Some((label, url)) = &page.link {
            content = content.push(
                row![
                    text_input(tr(t!("settings.prefs.linkText")), label)
                        .on_input(|s| Msg::SignaturePage(Command::LinkText(s)))
                        .size(TEXT_MD)
                        .padding(6),
                    text_input("https://", url)
                        .on_input(|s| Msg::SignaturePage(Command::LinkUrl(s)))
                        .size(TEXT_MD)
                        .padding(6),
                    action(
                        t!("compose.insert_link"),
                        Msg::SignaturePage(Command::InsertLink)
                    ),
                    action(
                        t!("settings.common.cancel"),
                        Msg::SignaturePage(Command::Link)
                    )
                ]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
            );
        }
        if let Some(error) = &editor.save_error {
            content = content.push(text(error).style(text::danger).size(TEXT_SM));
        }
        if editor.signature_id.is_none() {
            content = content.push(section_untitled(vec![
                toggle_row(
                    tr(t!("settings.signatures.default_new_messages")),
                    "",
                    editor.is_default,
                    Msg::SignatureEditorToggleDefault,
                ),
                toggle_row(
                    tr(t!("settings.signatures.default_replies")),
                    "",
                    editor.is_reply_default,
                    Msg::SignatureEditorToggleReplyDefault,
                ),
            ]));
        }
        content = content.push(
            row![
                action(t!("settings.prefs.try"), Msg::SignaturePage(Command::Try)),
                Space::new().width(Length::Fill),
                button(text(t!("settings.signatures.save")).size(TEXT_MD))
                    .padding([7, 15])
                    .style(theme::ButtonClass::Primary.style())
                    .on_press_maybe(
                        (editor.dirty && !page.saving).then_some(Msg::SignatureEditorSave)
                    )
            ]
            .align_y(Alignment::Center),
        );
        let items = container(scrollable(list).width(Length::Fill))
            .width(Length::FillPortion(1).max(240.))
            .height(260);
        panel = panel
            .push(row![items, container(content).width(Length::FillPortion(3))].spacing(SPACE_LG));
    }
    panel
        .push(section_with_subtitle(
            tr(t!("settings.signatures.defaults")),
            &account.email,
            vec![default_choice(state, false), default_choice(state, true)],
        ))
        .into()
}
