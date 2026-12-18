use iced::Task;

use crate::app::ReadyApp;
use crate::message::Message;
use crate::ui::sidebar::SidebarMessage;
use rtsk::db::queries_extra::new_mail::{NewMailRow, unread_inbox_messages_since_sync};

impl ReadyApp {
    /// Read the unread inbox mail that could need a desktop notification,
    /// for `account_id` or, until the starting state is recorded, for every
    /// account.
    pub(crate) fn look_for_new_mail(&self, account_id: Option<&str>) -> Task<Message> {
        let account_id = if self.new_mail.needs_priming() {
            None
        } else {
            account_id.map(str::to_owned)
        };
        let since_ms = self.new_mail.since_ms();
        let db = self.db.read_db_state();
        Task::perform(
            async move {
                db.with_read(move |conn| {
                    unread_inbox_messages_since_sync(
                        conn,
                        account_id.as_deref(),
                        since_ms,
                        crate::new_mail::LOOK_LIMIT,
                    )
                })
                .await
            },
            Message::NewMailLoaded,
        )
    }

    pub(crate) fn handle_new_mail_loaded(
        &mut self,
        result: Result<Vec<NewMailRow>, String>,
    ) -> Task<Message> {
        let rows = match result {
            Ok(rows) => rows,
            Err(e) => {
                log::warn!("new mail check failed: {e}");
                return Task::none();
            }
        };
        let first_look = self.new_mail.needs_priming();
        let prefs = &self.settings.committed_preferences;
        if first_look && prefs.notifications_enabled {
            crate::desktop_notifications::request_authorization();
        }
        let mut new = self.new_mail.take_new(rows);
        new.retain(|row| self.sidebar.focus.allows(&row.account_id));
        // The newest code goes to the clipboard as it arrives, when asked:
        // it then pastes straight into the app that awaits it.
        let copied = prefs
            .auto_copy_codes
            .then(|| crate::new_mail::newest_code(&new))
            .flatten();
        // Mail in another language is translated as it arrives, so that
        // opening it translated is instant.
        let to_translate: Vec<(String, String)> = new
            .iter()
            .map(|row| (row.account_id.clone(), row.message_id.clone()))
            .collect();
        let new_arrived = !new.is_empty();
        let wanted: Vec<NewMailRow> = new
            .into_iter()
            .filter(|row| crate::new_mail::should_notify(prefs, row))
            .collect();
        crate::desktop_notifications::post(&crate::new_mail::banners(&wanted, copied.as_deref()));
        let copy = copied.map_or_else(Task::none, |code| iced::clipboard::write(code).discard());
        let translate = match self.body_store.clone() {
            Some(body_store) if !to_translate.is_empty() => Task::future(
                crate::translation_cache::translate_new_mail(body_store, to_translate),
            )
            .discard(),
            _ => Task::none(),
        };
        let items = if new_arrived {
            self.reload_daily_items()
        } else {
            Task::none()
        };
        Task::batch([copy, translate, items])
    }

    /// Show the thread a clicked notification points at: select it when the
    /// list already holds it, otherwise open that account's inbox first.
    pub(crate) fn open_notified_thread(&mut self, identifier: &str) -> Task<Message> {
        let Some((account_id, thread_id)) = crate::new_mail::thread_of(identifier) else {
            return Task::none();
        };
        self.open_thread_of(account_id, thread_id)
    }

    /// Show the conversation `thread_id` of `account_id`: at once when the
    /// list on screen holds it, else from the account's inbox once it has
    /// loaded. A conversation the inbox no longer holds stays closed.
    pub(crate) fn open_thread_of(
        &mut self,
        account_id: String,
        thread_id: String,
    ) -> Task<Message> {
        if !self.sidebar.focus.allows(&account_id) {
            return Task::none();
        }
        if self.show_settings {
            self.close_settings();
        }
        if let Some(index) = self.notified_thread_index(&account_id, &thread_id) {
            self.thread_list.clear_multi_select();
            return self.handle_select_thread(index);
        }
        let Some(account_index) = self
            .sidebar
            .accounts
            .iter()
            .position(|account| account.id == account_id)
        else {
            return Task::none();
        };
        self.pending_notified_thread = Some((account_id, thread_id));
        self.handle_sidebar(SidebarMessage::SelectAccount(account_index))
    }

    /// Select the thread a notification click asked for once the list that
    /// holds it has loaded.
    pub(crate) fn select_pending_notified_thread(&mut self) -> Task<Message> {
        let Some((account_id, thread_id)) = self.pending_notified_thread.take() else {
            return Task::none();
        };
        match self.notified_thread_index(&account_id, &thread_id) {
            Some(index) => self.handle_select_thread(index),
            None => Task::none(),
        }
    }

    fn notified_thread_index(&self, account_id: &str, thread_id: &str) -> Option<usize> {
        self.thread_list
            .threads
            .iter()
            .position(|thread| thread.account_id == account_id && thread.id == thread_id)
    }
}
