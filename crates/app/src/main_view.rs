use crate::app::{AppMode, DIVIDER_WIDTH, Divider, ReadyApp};
use crate::command_dispatch;
use crate::component::Component;
use crate::message::Message;
use crate::pop_out::{self, PopOutWindow};
use crate::ui;
use crate::ui::add_account::AddAccountWizard;
use crate::ui::layout::{
    APP_RAIL_WIDTH, DRAG_GHOST_MAX_WIDTH, ICON_MD, PAD_ICON_BTN, PANE_GAP, READING_PANE_MIN_WIDTH,
    SPACE_SM, SPACE_XS, TEXT_MD, THREAD_LIST_MIN_WIDTH,
};
use cmdk::current_platform;
use iced::widget::{Space, column, container, mouse_area, row, stack};
use iced::{Element, Length, Padding, Point, Task};
use rust_i18n::t;

impl ReadyApp {
    pub(crate) fn view(&self, window_id: iced::window::Id) -> Element<'_, Message> {
        if window_id == self.main_window_id {
            return self.view_main_window();
        }

        if let Some(pop_out) = self.pop_out_windows.get(&window_id) {
            return match pop_out {
                PopOutWindow::MessageView(state) => pop_out::message_view::view_message_window(
                    window_id,
                    state,
                    &self.sidebar.accounts,
                ),
                PopOutWindow::Compose(state) => pop_out::compose::view_compose_window(
                    window_id,
                    state,
                    None,
                    &self.settings.signatures,
                    self.window
                        .extensions
                        .shortcut_label(crate::extension_store::SIGNATURES)
                        .is_some(),
                ),
                PopOutWindow::Calendar(_) => ui::calendar::calendar_layout(&self.calendar)
                    .map(|m| Message::Calendar(Box::new(m))),
            };
        }

        ui::widgets::empty_placeholder(t!("main.window.not_found"), "")
    }

    #[cfg_attr(feature = "hotpath", hotpath::measure)]
    pub(crate) fn view_main_window(&self) -> Element<'_, Message> {
        if !ui::theme::azur::active(&self.theme())
            && let Some(editor) = self.side_panel.studio.view(self.window.width)
        {
            return editor;
        }
        let window = self.view_main_window_content();
        // The window is always the first layer of the same stack, card or
        // not: a root that changed kind would rebuild every widget's state,
        // sending the lists back to their top and taking the keyboard from
        // the message being written each time the card came or went.
        let mut layers = stack![window];
        if let Some(banner) = ui::update_banner::view(&self.updater, self.settings.auto_update) {
            layers = layers.push(banner.map(Message::Updater));
        }
        layers.into()
    }

    fn view_main_window_content(&self) -> Element<'_, Message> {
        if let Some(ref wizard) = self.add_account_wizard {
            if self.no_accounts {
                return self.view_first_launch_modal(wizard);
            }
            return self.view_with_add_account_modal(wizard);
        }

        let layout = self.view_main_layout();

        // The layout keeps the same wrapper and the same first layer below,
        // whatever is open over it: a tree that changed shape would rebuild
        // every widget's state, sending the lists back to their top and
        // taking the keyboard from the message being written.
        let area = mouse_area(layout);
        let main_layout: Element<'_, Message> = if self.dragging.is_some() {
            area.on_move(Message::DividerDragMove)
                .on_release(Message::DividerDragEnd)
                .interaction(iced::mouse::Interaction::ResizingHorizontally)
                .into()
        } else {
            area.into()
        };

        if let Some((threads, messages)) = self.pending_permanent_delete.as_ref() {
            use ui::dialog::{DialogAction, alert_dialog};
            // What goes: each message selected, in a list showing one row
            // per message, or each conversation.
            let count = threads
                .iter()
                .map(|key| messages.get(key).map_or(1, Vec::len))
                .sum::<usize>();
            let (title, body) = if count == 1 {
                (
                    t!("main.permanent_delete.title_one"),
                    t!("main.permanent_delete.body_one"),
                )
            } else {
                (
                    t!("main.permanent_delete.title_other", count = count),
                    t!("main.permanent_delete.body_other", count = count),
                )
            };
            let dialog = alert_dialog(
                title,
                body,
                vec![
                    DialogAction::default_action(
                        t!("main.permanent_delete.cancel"),
                        Message::CancelPermanentDelete,
                    ),
                    DialogAction::destructive(
                        t!("main.permanent_delete.confirm"),
                        Message::ConfirmPermanentDelete,
                    ),
                ],
                None,
            );
            ui::modal_overlay::modal_overlay(
                main_layout,
                dialog,
                ui::modal_overlay::ModalSurface::Modal,
                Message::Noop,
            )
        } else if let Some(dialog) = self.folder_dialog.as_ref() {
            ui::modal_overlay::modal_overlay(
                main_layout,
                dialog.view().map(Message::FolderDialog),
                ui::modal_overlay::ModalSurface::Modal,
                Message::Noop,
            )
        } else if let Some(dialog) = self.commitment_dialog.as_ref() {
            ui::modal_overlay::modal_overlay(
                main_layout,
                dialog.view().map(Message::CommitmentDialog),
                ui::modal_overlay::ModalSurface::Modal,
                Message::Noop,
            )
        } else if let Some(list) = self.commitment_list.as_ref() {
            ui::modal_overlay::modal_overlay(
                main_layout,
                list.view().map(Message::CommitmentList),
                ui::modal_overlay::ModalSurface::Modal,
                Message::Noop,
            )
        } else if let Some(dialog) = self.recipients_dialog.as_ref() {
            ui::modal_overlay::modal_overlay(
                main_layout,
                dialog.view().map(Message::RecipientsDialog),
                ui::modal_overlay::ModalSurface::Modal,
                Message::Noop,
            )
        } else if self.palette.is_open() {
            let palette_widget = self.palette.view().map(Message::Palette);

            let palette_positioned = container(palette_widget)
                .width(Length::Fill)
                .padding(iced::Padding {
                    top: ui::layout::PALETTE_TOP_OFFSET,
                    right: 0.0,
                    bottom: 0.0,
                    left: 0.0,
                })
                .align_x(iced::Alignment::Center);

            ui::modal_overlay::modal_overlay(
                main_layout,
                palette_positioned,
                ui::modal_overlay::ModalSurface::Modal,
                Message::Noop,
            )
        } else if let Some(ref pending) = self.pending_chord {
            let chord_display = pending.first.display(current_platform());
            let indicator = ui::palette::chord_indicator::<Message>(&chord_display);
            let indicator_positioned = container(indicator)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_y(iced::Alignment::End);
            stack![main_layout, indicator_positioned].into()
        } else {
            stack![main_layout].into()
        }
    }

    pub(crate) fn view_first_launch_modal<'a>(
        &'a self,
        wizard: &'a AddAccountWizard,
    ) -> Element<'a, Message> {
        use ui::layout::{ACCOUNT_MODAL_MAX_HEIGHT, ACCOUNT_MODAL_WIDTH};

        let modal_content = wizard.view().map(Message::AddAccount);

        let modal = container(modal_content)
            .width(Length::Fixed(ACCOUNT_MODAL_WIDTH))
            .height(Length::Fit.max(ACCOUNT_MODAL_MAX_HEIGHT))
            .padding(ui::layout::PAD_SETTINGS_CONTENT)
            .style(ui::theme::ContainerClass::Elevated.style());

        container(modal)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .style(ui::theme::ContainerClass::Content.style())
            .into()
    }

    pub(crate) fn view_with_add_account_modal<'a>(
        &'a self,
        wizard: &'a AddAccountWizard,
    ) -> Element<'a, Message> {
        use ui::layout::{ACCOUNT_MODAL_MAX_HEIGHT, ACCOUNT_MODAL_WIDTH};

        let base_layout = self.view_main_layout();

        let modal_content = wizard.view().map(Message::AddAccount);

        // `DialogCard` matches the alert/form dialogs from `ui::dialog`:
        // opaque window-like surface with a soft drop shadow, so the
        // wizard reads as a peer of the GNOME-HIG-style confirmation
        // dialogs rather than a generic Elevated card.
        let modal = container(modal_content)
            .width(Length::Fixed(ACCOUNT_MODAL_WIDTH))
            .height(Length::Fit.max(ACCOUNT_MODAL_MAX_HEIGHT))
            .padding(ui::layout::PAD_SETTINGS_CONTENT)
            .style(ui::theme::ContainerClass::DialogCard.style());

        ui::modal_overlay::modal_overlay(
            base_layout,
            modal,
            ui::modal_overlay::ModalSurface::Modal,
            Message::Noop,
        )
    }

    pub(crate) fn reader_for_window(&self, window: iced::window::Id) -> Option<iced::window::Id> {
        if window == self.main_window_id {
            return self.visible_reader().map(|(id, _)| id);
        }
        matches!(
            self.pop_out_windows.get(&window),
            Some(PopOutWindow::MessageView(_))
        )
        .then_some(window)
    }

    pub(crate) fn visible_reader(
        &self,
    ) -> Option<(iced::window::Id, &pop_out::message_view::MessageViewState)> {
        let id = self.side_panel.active_reader?;
        if self.app_mode != AppMode::Mail
            || self.show_settings
            || self.side_panel.studio.open
            || self.side_panel.library_open
            || self.add_account_wizard.is_some()
            || !ui::theme::azur::active(&self.theme())
        {
            return None;
        }
        let PopOutWindow::MessageView(view) = self.pop_out_windows.get(&id)? else {
            return None;
        };
        Some((id, view))
    }

    /// The whole main window below any modal: title bar with search, app
    /// rail, and the floating panes for the current mode.
    #[cfg_attr(feature = "hotpath", hotpath::measure)]
    pub(crate) fn view_main_layout(&self) -> Element<'_, Message> {
        let azur = ui::theme::azur::active(&self.theme());
        let composing = self.inline_compose_for_selected_thread().is_some();
        let studio = &self.side_panel.studio;
        let library = self.side_panel.library_open && !studio.open;
        if library && !azur {
            return ui::side_panel::extensions::library(
                &self.settings,
                self.inline_compose_for_selected_thread().is_some(),
            );
        }
        let search = if azur {
            ui::search_scope::field(
                ui::search_scope::scope_button(
                    &self.search_scope,
                    &self.search_scope_in_effect(),
                    &self.sidebar.accounts,
                    true,
                ),
                self.search_sender.as_deref(),
                self.thread_list.search_bar().map(Message::ThreadList),
                !self.search_query.text().is_empty() || self.search_sender.is_some(),
            )
        } else {
            ui::search_scope::search_field(
                &self.search_scope,
                &self.search_scope_in_effect(),
                &self.sidebar.accounts,
                self.search_sender.as_deref(),
                self.thread_list.search_bar().map(Message::ThreadList),
                !self.search_query.text().is_empty() || self.search_sender.is_some(),
            )
        };
        // The field stays wrapped whether or not the menu shows: changing the
        // widget tree around it would rebuild the field and drop its focus.
        let mut search = ui::anchored_overlay::anchored_overlay(search)
            .on_dismiss(Message::SearchSuggest(
                ui::search_suggest::SearchSuggestMessage::Close,
            ))
            .base_clicks_pass();
        if let Some(menu) =
            ui::search_suggest::view(&self.search_suggest, &self.thread_list.typeahead)
        {
            search = search.popup(menu);
        }
        let search: Element<'_, Message> = if library {
            ui::side_panel::library::search(&self.side_panel.catalog_view)
        } else {
            search.into()
        };
        let rail = if azur {
            ui::chrome::rail(
                self.app_mode,
                self.show_settings,
                self.commitment_list.is_some(),
                library,
                true,
            )
        } else {
            ui::chrome::app_rail(
                self.app_mode,
                self.show_settings,
                self.commitment_list.is_some(),
            )
        };
        let reader = self.visible_reader();
        let body: Element<'_, Message> = if let Some(editor) = studio.view(self.window.width) {
            editor
        } else if library {
            ui::side_panel::library::view(&self.settings, &self.side_panel.catalog_view, composing)
        } else if self.show_settings {
            pane(self.settings.view().map(Message::Settings))
        } else if let Some((id, state)) = reader {
            iced::widget::keyed_column([(
                id,
                pop_out::message_view::view_message_window(id, state, &self.sidebar.accounts),
            )])
            .height(Length::Fill)
            .width(Length::Fill)
            .into()
        } else {
            match self.app_mode {
                AppMode::Calendar => pane(
                    ui::calendar::calendar_layout(&self.calendar)
                        .map(|m| Message::Calendar(Box::new(m))),
                ),
                AppMode::Mail if self.calendar_pop_out_id().is_none() => {
                    ui::calendar::with_surfaces(self.view_mail_body(), &self.calendar, |message| {
                        Message::Calendar(Box::new(message))
                    })
                }
                AppMode::Mail => self.view_mail_body(),
            }
        };

        if azur {
            let name = self
                .sidebar
                .selected_account_index()
                .and_then(|index| self.sidebar.accounts.get(index))
                .or_else(|| self.sidebar.accounts.first())
                .map(ui::search_scope::mailbox_label);
            let mut drafts: Vec<_> = self
                .pop_out_windows
                .iter()
                .filter_map(|(&id, window)| match window {
                    PopOutWindow::Compose(state) if state.inline => {
                        Some((id, state.subject.as_str()))
                    }
                    _ => None,
                })
                .collect();
            drafts.sort_unstable_by_key(|(id, _)| *id);
            let tabs = ui::chrome::WorkspaceTabs {
                readers: self
                    .side_panel
                    .reading_tabs
                    .iter()
                    .filter_map(|&id| {
                        let PopOutWindow::MessageView(view) = self.pop_out_windows.get(&id)? else {
                            return None;
                        };
                        Some((id, view.subject.as_deref().unwrap_or_default()))
                    })
                    .collect(),
                reader: reader.map(|(id, _)| id),
                drafts,
                current: self.inline_compose,
                library: self.side_panel.library_tab,
                calendar: self.side_panel.calendar_tab,
                menu: self.side_panel.tab_menu,
            };
            let bar = ui::chrome::workspace_bar(
                self.app_mode,
                library,
                (&self.thread_list.folder_name, tabs),
                studio.tab(),
                search,
                name,
                ui::update_banner::pill(&self.updater).map(|pill| pill.map(Message::Updater)),
            );
            let workspace: Element<'_, Message> = if studio.open {
                body
            } else {
                row![
                    rail,
                    container(Space::new())
                        .width(1)
                        .height(Length::Fill)
                        .style(ui::theme::azur::line),
                    body
                ]
                .height(Length::Fill)
                .into()
            };
            return column![
                bar,
                ui::widgets::divider(),
                workspace,
                self.status_bar_view()
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
        }
        let workspace = container(row![rail, body].height(Length::Fill))
            .padding(Padding {
                top: PANE_GAP,
                right: PANE_GAP,
                bottom: PANE_GAP,
                left: 0.0,
            })
            .width(Length::Fill)
            .height(Length::Fill);

        container(column![
            ui::chrome::title_bar(
                search,
                ui::update_banner::pill(&self.updater).map(|pill| pill.map(Message::Updater)),
            ),
            workspace,
            self.status_bar_view()
        ])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(ui::theme::ContainerClass::Canvas.style())
        .into()
    }

    /// Mail mode: ribbon over folders, message list and reading pane (or
    /// the chat timeline when a chat is open).
    fn view_mail_body(&self) -> Element<'_, Message> {
        let ctx = command_dispatch::build_context(self);
        let azur = ui::theme::azur::active(&self.theme());
        let ribbon = ui::toolbar::toolbar(
            &self.toolbar,
            &self.registry,
            &ctx,
            (self.side_panel.open, &self.window.extensions, azur),
            &self.sidebar.selection,
            self.move_menu.as_ref(),
            self.category_menu.as_ref(),
        );
        let folders = self.sidebar.folder_content(azur).map(Message::Sidebar);
        let slide = self.side_panel.slide.current().map(|(_, slide)| slide);
        let current = (self.sidebar_width, self.thread_list_width);
        let previous = slide
            .and(self.side_panel.previous_widths)
            .unwrap_or(current);
        let ((closed_sidebar, closed_list), (open_sidebar, open_list)) = if self.side_panel.open {
            (previous, current)
        } else {
            (current, previous)
        };
        let sidebar = ui::motion::resize(
            if azur {
                ui::chrome::folders(
                    self.sidebar.account_switcher().map(Message::Sidebar),
                    folders,
                    &self.sidebar.folder_query,
                )
            } else {
                pane(folders)
            },
            slide,
            self.side_panel.open,
            closed_sidebar,
            open_sidebar,
        );
        let divider_sidebar = self.build_divider(Divider::Sidebar);

        let mut panes: Element<'_, Message> = if self.active_chat.is_some() {
            let chat_view: Element<'_, Message> = if let Some(ref timeline) = self.chat_timeline {
                timeline.view().map(Message::ChatTimeline)
            } else {
                container(
                    iced::widget::text(t!("main.chat.none_selected"))
                        .style(ui::theme::TextClass::Muted.style()),
                )
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .into()
            };
            row![pane(chat_view)].height(Length::Fill).into()
        } else {
            // The person whose mail is listed is named above the results.
            let results = self.thread_list.view().map(Message::ThreadList);
            let results: Element<'_, Message> = match self.search_person() {
                Some(person) => iced::widget::column![ui::search_person::card(person), results]
                    .height(Length::Fill)
                    .into(),
                None => results,
            };
            let open_width =
                if azur && (open_list - ui::layout::THREAD_LIST_WIDTH).abs() < f32::EPSILON {
                    (self.window.width * ui::layout::AZUR_LIST_RATIO)
                        .clamp(THREAD_LIST_MIN_WIDTH, open_list)
                } else {
                    open_list
                };
            let thread_list = ui::motion::resize(
                pane(results),
                slide,
                self.side_panel.open,
                closed_list,
                open_width,
            );
            let divider_thread = self.build_divider(Divider::ThreadList);
            let reading_pane = match self.inline_compose_for_selected_thread() {
                Some((id, state)) => {
                    // The files of the message answered, from the
                    // conversation open behind the reply.
                    let attachments = state
                        .reply_source_message_id
                        .as_deref()
                        .and_then(|message_id| self.reading_pane.attachments_of(message_id))
                        .map(|chips| chips.map(Message::ReadingPane));
                    pane(
                        iced::widget::keyed::Column::new()
                            .push(
                                id,
                                pop_out::compose::view_compose_window(
                                    id,
                                    state,
                                    attachments,
                                    &self.settings.signatures,
                                    self.window
                                        .extensions
                                        .shortcut_label(crate::extension_store::SIGNATURES)
                                        .is_some(),
                                ),
                            )
                            .into(),
                    )
                }
                None => pane(self.reading_pane.view_with_commands(
                    &self.sidebar.accounts,
                    &self.registry,
                    &self.binding_table,
                    &ctx,
                    slide.is_none(),
                )),
            };
            row![thread_list, divider_thread, reading_pane]
                .height(Length::Fill)
                .into()
        };
        let mut sidebar = Some((sidebar, divider_sidebar));
        if !azur && let Some((folders, divider)) = sidebar.take() {
            panes = row![folders, divider, panes].height(Length::Fill).into();
        }
        // Keep the first child stable across toggles to preserve scroll and draft focus.
        let mut split = row![panes].height(Length::Fill);
        if self.side_panel.open || slide.is_some() {
            let accounts: Vec<(&str, &str)> = self
                .sidebar
                .accounts
                .iter()
                .map(|account| {
                    let name = account
                        .account_name
                        .as_deref()
                        .or(account.display_name.as_deref())
                        .unwrap_or(&account.email);
                    (account.id.as_str(), name)
                })
                .collect();
            let panel: Element<'_, Message> = row![
                self.build_divider(Divider::Extensions),
                container(ui::side_panel::view(
                    &self.window.extensions,
                    &self.side_panel,
                    self.inline_compose_for_selected_thread().is_some(),
                    self.template_account(),
                    self.calendar.week_start,
                    ui::side_panel::Sources {
                        calendars: ui::side_panel::my_day::by_account(
                            &self.calendar.calendars,
                            &accounts
                        )
                        .into_iter()
                        .filter_map(|mut group| {
                            group
                                .calendars
                                .retain(|calendar| self.sidebar.focus.allows(&calendar.account_id));
                            (!group.calendars.is_empty()).then_some(group)
                        })
                        .collect(),
                        subscriptions: &self.settings.subscriptions,
                        focus: &self.sidebar.focus,
                    },
                    &accounts,
                ))
                .width(self.extension_width())
                .height(Length::Fill),
            ]
            .width(self.extension_width() + DIVIDER_WIDTH)
            .height(Length::Fill)
            .into();
            split = split.push(ui::motion::panel(panel, slide));
        }
        let panes: Element<'_, Message> = split.into();

        let body: Element<'_, Message> = if let Some((folders, divider)) = sidebar {
            row![
                folders,
                divider,
                column![ribbon, ui::widgets::divider(), panes]
                    .height(Length::Fill)
                    .width(Length::Fill)
            ]
            .height(Length::Fill)
            .into()
        } else {
            column![ribbon, panes]
                .spacing(PANE_GAP)
                .height(Length::Fill)
                .into()
        };
        match self
            .thread_drag
            .as_ref()
            .and_then(crate::handlers::thread_drag::ThreadDrag::ghost)
        {
            Some(ghost) => ui::anchored_overlay::anchored_overlay(body)
                .popup(self.thread_drag_ghost(&ghost))
                .anchor_point(ghost.cursor + iced::Vector::new(SPACE_SM, SPACE_SM))
                .popup_width(DRAG_GHOST_MAX_WIDTH)
                .into(),
            None => body,
        }
    }

    /// The label that follows the pointer while messages are dragged: the
    /// subject of one message, or how many.
    fn thread_drag_ghost(
        &self,
        ghost: &crate::handlers::thread_drag::DragGhost<'_>,
    ) -> Element<'_, Message> {
        let label = if ghost.count == 1 {
            let (account_id, thread_id) = ghost.pressed;
            self.thread_list
                .threads
                .iter()
                .find(|t| t.account_id == account_id && t.id == thread_id)
                .and_then(|thread| thread.subject.clone())
                .filter(|subject| !subject.trim().is_empty())
                .unwrap_or_else(|| t!("main.no_subject").into_owned())
        } else {
            t!("main.drag.messages", count = ghost.count).into_owned()
        };
        container(
            row![
                crate::icon::mail()
                    .size(ICON_MD)
                    .style(iced::widget::text::secondary),
                iced::widget::text(label)
                    .size(TEXT_MD)
                    .style(iced::widget::text::base)
                    .wrapping(iced::widget::text::Wrapping::None)
                    .ellipsis(iced::widget::text::Ellipsis::End),
            ]
            .spacing(SPACE_XS)
            .align_y(iced::Alignment::Center),
        )
        .padding(PAD_ICON_BTN)
        .style(ui::theme::ContainerClass::SelectMenu.style())
        .into()
    }

    /// The inline compose, when it is a new message, belongs to the
    /// conversation or draft on screen, or no conversation is selected.
    pub(crate) fn inline_compose_for_selected_thread(
        &self,
    ) -> Option<(iced::window::Id, &pop_out::compose::ComposeState)> {
        let id = self.inline_compose?;
        let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get(&id) else {
            return None;
        };
        if state.inline && ui::theme::azur::active(&self.theme()) {
            return Some((id, state));
        }
        let Some(reply_thread_id) = state.reply_thread_id.as_deref() else {
            return Some((id, &**state));
        };
        let Some(selected) = self
            .thread_list
            .selected_thread
            .and_then(|idx| self.thread_list.threads.get(idx))
        else {
            return Some((id, &**state));
        };
        // The source draft may belong to a different thread from the
        // reply. A failed save must also leave the editor within reach.
        (state.draft_dirty
            || selected.id == reply_thread_id
            || state.edits_draft_row(&selected.account_id, &selected.id))
        .then_some((id, &**state))
    }

    pub(crate) fn handle_divider_drag(&mut self, point: Point) -> Task<Message> {
        // Panes start right of the app rail and stop one gap short of the
        // window edge.
        let point = Point::new(point.x - APP_RAIL_WIDTH, point.y);
        // Available width for the three main panels (excludes the side
        // panel when open, and both dividers).
        let available = self.window.width
            - APP_RAIL_WIDTH
            - PANE_GAP
            - 2.0 * DIVIDER_WIDTH
            - self.side_panel_used();

        if self.dragging.is_some() {
            self.side_panel.slide = Default::default();
            self.side_panel.previous_widths = None;
        }
        match self.dragging {
            Some(Divider::Extensions) => {
                self.window.extensions.width =
                    (self.window.width - APP_RAIL_WIDTH - point.x - PANE_GAP).clamp(246.0, 720.0);
                self.settings.extensions.width = self.window.extensions.width;
                self.clamp_panel_widths();
            }
            Some(Divider::Sidebar) => {
                // max: leave room for thread list min + reading pane min
                let max_sidebar = available - THREAD_LIST_MIN_WIDTH - READING_PANE_MIN_WIDTH;
                let min_sidebar = self.sidebar.density.sidebar_min_width();
                self.sidebar_width = point.x.clamp(min_sidebar, max_sidebar.max(min_sidebar));
            }
            Some(Divider::ThreadList) => {
                // max: leave room for reading pane min
                let max_thread_list = available - self.sidebar_width - READING_PANE_MIN_WIDTH;
                let new_width = (point.x - self.sidebar_width - DIVIDER_WIDTH).clamp(
                    THREAD_LIST_MIN_WIDTH,
                    max_thread_list.max(THREAD_LIST_MIN_WIDTH),
                );
                self.thread_list_width = new_width;
            }
            None => {}
        }
        Task::none()
    }

    /// Clamp sidebar and thread-list widths so that all three panels
    /// respect their minimums at the current window size.  Called after
    /// every main-window resize.
    pub(crate) fn clamp_panel_widths(&mut self) {
        let available = self.window.width
            - APP_RAIL_WIDTH
            - PANE_GAP
            - 2.0 * DIVIDER_WIDTH
            - self.side_panel_used();

        // 1. Ensure sidebar doesn't exceed what leaves room for the other
        //    two panels at their minimums.
        let min_sidebar = self.sidebar.density.sidebar_min_width();
        let max_sidebar =
            (available - THREAD_LIST_MIN_WIDTH - READING_PANE_MIN_WIDTH).max(min_sidebar);
        self.sidebar_width = self.sidebar_width.clamp(min_sidebar, max_sidebar);

        // 2. Ensure thread list doesn't exceed what leaves room for the
        //    reading pane at its minimum.
        let max_thread_list =
            (available - self.sidebar_width - READING_PANE_MIN_WIDTH).max(THREAD_LIST_MIN_WIDTH);
        self.thread_list_width = self
            .thread_list_width
            .clamp(THREAD_LIST_MIN_WIDTH, max_thread_list);
    }

    /// Width the open side panel and its gap take from the mail panes.
    fn extension_width(&self) -> f32 {
        self.window
            .extensions
            .width
            .clamp(246.0, (self.window.width * 0.46).clamp(246.0, 720.0))
    }
    fn side_panel_used(&self) -> f32 {
        if self.side_panel.open {
            self.extension_width() + DIVIDER_WIDTH
        } else {
            0.0
        }
    }

    pub(crate) fn build_divider(&self, divider: Divider) -> Element<'_, Message> {
        let highlighted = self.hovered_divider == Some(divider) || self.dragging == Some(divider);
        mouse_area(ui::widgets::pane_separator(divider, highlighted))
            .on_press(Message::DividerDragStart(divider))
            .on_release(Message::DividerDragEnd)
            .on_enter(Message::DividerHover(divider))
            .on_exit(Message::DividerUnhover)
            .interaction(iced::mouse::Interaction::ResizingHorizontally)
            .into()
    }

    /// Render the status bar, respecting the `sync_status_bar` setting.
    /// When the setting is off, returns an empty zero-height element.
    pub(crate) fn status_bar_view(&self) -> Element<'_, Message> {
        if self.settings.sync_status_bar || self.status_bar.has_pending_send() {
            self.status_bar
                .view_with_system_status(&self.service_health, self.index_rebuild_progress.as_ref())
                .map(Message::StatusBar)
        } else {
            Space::new().width(0).height(0).into()
        }
    }
}

/// Wraps a pane's content in the rounded card that floats on the canvas.
fn pane<'a>(content: Element<'a, Message>) -> Element<'a, Message> {
    ui::pane_card::pane_card(content)
}
