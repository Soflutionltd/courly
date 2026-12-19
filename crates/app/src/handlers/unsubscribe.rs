//! Leaving a mailing list: the reading pane says how, this carries it out.

use iced::Task;
use rust_i18n::t;

use crate::app::ReadyApp;
use crate::message::Message;
use crate::unsubscribe::{UnsubscribeMethod, UnsubscribeStatus};

/// How far back the Settings list of mailing lists looks.
const SUBSCRIPTIONS_WINDOW_DAYS: i64 = 90;
/// The most senders the Settings list shows.
const SUBSCRIPTIONS_MAX: i64 = 100;

impl ReadyApp {
    /// Carry out leaving a list the way its message offers.
    pub(crate) fn unsubscribe(
        &mut self,
        message_id: String,
        account_id: &str,
        method: UnsubscribeMethod,
    ) -> Task<Message> {
        match method {
            UnsubscribeMethod::OneClick { url } => {
                let account_id = account_id.to_owned();
                Task::perform(crate::unsubscribe::post_one_click(url), move |result| {
                    Message::UnsubscribeFinished {
                        account_id: account_id.clone(),
                        message_id: message_id.clone(),
                        result,
                    }
                })
            }
            UnsubscribeMethod::Mail { to, subject, body } => {
                self.send_unsubscribe_mail(message_id, account_id, to, subject, body)
            }
            UnsubscribeMethod::Page { url } => {
                let email = self
                    .sidebar
                    .accounts
                    .iter()
                    .find(|account| account.id == account_id)
                    .map(|account| account.email.clone());
                let account_id = account_id.to_owned();
                Task::perform(crate::unsubscribe::visit_page(url, email), move |result| {
                    Message::UnsubscribeFinished {
                        account_id: account_id.clone(),
                        message_id: message_id.clone(),
                        result,
                    }
                })
            }
        }
    }

    /// The one-click POST or the background page visit answered, or failed to.
    pub(crate) fn handle_unsubscribe_finished(
        &mut self,
        account_id: &str,
        message_id: &str,
        result: Result<UnsubscribeStatus, String>,
    ) -> Task<Message> {
        let status = match result {
            Ok(status) => status,
            Err(error) => {
                log::warn!("unsubscribe failed: {error}");
                UnsubscribeStatus::Failed(error)
            }
        };
        self.finish_unsubscribe(account_id, message_id, status)
    }

    /// Settle leaving a list in the pane and the status bar.
    pub(crate) fn finish_unsubscribe(
        &mut self,
        account_id: &str,
        message_id: &str,
        status: UnsubscribeStatus,
    ) -> Task<Message> {
        let toast = match &status {
            UnsubscribeStatus::Done => Some(t!("main.action.unsubscribed")),
            UnsubscribeStatus::Requested => Some(t!("main.reading_pane.unsubscribe_requested")),
            UnsubscribeStatus::Failed(error) => {
                Some(t!("main.reading_pane.unsubscribe_failed", error = error))
            }
            UnsubscribeStatus::Ready | UnsubscribeStatus::Working => None,
        };
        if let Some(toast) = toast {
            self.status_bar.show_confirmation(toast.into_owned());
        }
        if let Some(subscription) = self.settings.subscriptions.iter_mut().find(|subscription| {
            subscription.account_id == account_id && subscription.message_id == message_id
        }) {
            subscription.status = status.clone();
        }
        self.reading_pane
            .finish_unsubscribe(account_id, message_id, status)
            .map(Message::ReadingPane)
    }

    /// Read the mailing lists of the last months for the Settings list:
    /// every sender whose latest message still offers a way out.
    pub(crate) fn load_subscriptions(&self) -> Task<Message> {
        let db = std::sync::Arc::clone(&self.db);
        let since_ms =
            jiff::Timestamp::now().as_millisecond() - SUBSCRIPTIONS_WINDOW_DAYS * 86_400_000;
        Task::perform(
            async move {
                let rows = rtsk::db::queries_extra::db_get_list_senders(
                    &db.read_db_state(),
                    since_ms,
                    SUBSCRIPTIONS_MAX,
                )
                .await?;
                Ok(rows
                    .into_iter()
                    // A bill or a payment reminder carries list headers too.
                    .filter(|row| {
                        !crate::unsubscribe::is_transactional(
                            row.latest_subject.as_deref(),
                            std::iter::empty(),
                        )
                    })
                    .filter_map(|row| {
                        let method =
                            crate::unsubscribe::method_for(crate::unsubscribe::ListHeaders {
                                list_unsubscribe: row.list_unsubscribe.as_deref(),
                                list_unsubscribe_post: row.list_unsubscribe_post.as_deref(),
                                auth_results: row.auth_results.as_deref(),
                                body_html: None,
                            })?;
                        Some(crate::ui::settings::Subscription {
                            account_id: row.account_id,
                            account_email: row.account_email,
                            address: row.from_address,
                            name: row.from_name.filter(|name| !name.trim().is_empty()),
                            count: row.message_count,
                            read_count: row.read_count,
                            message_id: row.latest_message_id,
                            method,
                            status: UnsubscribeStatus::Ready,
                        })
                    })
                    .collect())
            },
            Message::SubscriptionsLoaded,
        )
    }

    /// The mailing lists were read. A list being left, or left this session,
    /// keeps saying so across reloads.
    pub(crate) fn handle_subscriptions_loaded(
        &mut self,
        result: Result<Vec<crate::ui::settings::Subscription>, String>,
    ) {
        self.side_panel.my_day.daily.news_loading = false;
        self.side_panel.my_day.daily.news_failed = result.is_err();
        let mut loaded = match result {
            Ok(loaded) => loaded,
            Err(error) => {
                log::warn!("subscriptions not loaded: {error}");
                return;
            }
        };
        for subscription in &mut loaded {
            if let Some(known) = self.settings.subscriptions.iter().find(|known| {
                known.account_id == subscription.account_id && known.address == subscription.address
            }) && known.status != UnsubscribeStatus::Ready
            {
                subscription.status = known.status.clone();
            }
        }
        self.settings.subscriptions = loaded;
    }

    /// Send the RFC 2369 `mailto:` message from the account that received
    /// the newsletter. It goes out right away, without the undo delay.
    fn send_unsubscribe_mail(
        &mut self,
        message_id: String,
        account_id: &str,
        to: String,
        subject: String,
        body: String,
    ) -> Task<Message> {
        let Some(account) = self
            .sidebar
            .accounts
            .iter()
            .find(|account| account.id == account_id)
        else {
            return self.finish_unsubscribe(
                account_id,
                &message_id,
                UnsubscribeStatus::Failed(
                    t!("main.reading_pane.unsubscribe_no_account").into_owned(),
                ),
            );
        };
        let from = match account.display_name.as_deref() {
            Some(name) => format!("{name} <{}>", account.email),
            None => account.email.clone(),
        };
        let request = service_api::actions::SendRequest {
            draft_id: uuid::Uuid::new_v4().to_string(),
            account_id: account.id.clone(),
            from,
            to: vec![to],
            cc: Vec::new(),
            bcc: Vec::new(),
            subject: Some(subject),
            body_html: format!("<p>{}</p>", escape_html(&body)),
            body_text: body,
            attachments: Vec::new(),
            in_reply_to: None,
            references: None,
            thread_id: None,
            source_message_id: None,
            intent: service_api::actions::SendIntent::New,
            request_read_receipt: false,
            importance: None,
        };
        self.dispatch_unsubscribe_send(message_id, request)
    }
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
