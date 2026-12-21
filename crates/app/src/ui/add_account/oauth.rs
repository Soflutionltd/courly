use iced::widget::{Space, column, text};
use iced::{Alignment, Element, Length, Task};
use rust_i18n::t;

use crate::font;
use crate::ui::layout::*;

use super::state::{
    AddAccountEvent, AddAccountMessage, AddAccountStep, AddAccountWizard, AdminConsentTarget,
    OAuthSuccess,
};
use super::views::{ghost_button, primary_button};

/// Redirect URI passed to IdPs during RFC 7591 dynamic client registration.
///
/// The actual loopback listener bound by `rtsk::oauth::run_oauth_authorization_flow`
/// formats its redirect URI as `http://127.0.0.1:{actual_port}` (no path
/// suffix). Defaults to port 17248 - `bind_oauth_listener` tries that
/// first - so registering with the same string maximises IdP match
/// probability. If the IdP enforces an exact match and the runtime port
/// differs (17248 already taken), we fall through to the IdP's reject
/// path; in practice most loopback-friendly IdPs accept any 127.0.0.1
/// port per RFC 8252 §7.3.
const OAUTH_REDIRECT_URI: &str = "http://127.0.0.1:17248";

impl AddAccountWizard {
    /// Start the OAuth flow for re-auth, using the stored provider info.
    ///
    /// `oauth_extra_scopes` is the raw space-separated value from
    /// `accounts.oauth_extra_scopes`; parsed and merged with whatever
    /// scope set discovery or the registry produced for this provider.
    /// Pass `None` for new-account flows where no account row exists yet.
    pub(super) fn start_reauth_oauth(
        &mut self,
        oauth_provider: Option<&str>,
        oauth_client_id: Option<&str>,
        oauth_extra_scopes: Option<&str>,
    ) -> Task<AddAccountMessage> {
        let provider_id = oauth_provider.unwrap_or("").to_string();
        let (client_id, desktop_secret) = if provider_id == "google" {
            configured_google_client(oauth_client_id)
        } else {
            let id = oauth_client_id
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| resolve_client_id(&provider_id));
            (id, None)
        };
        let extras = parse_extra_scopes(oauth_extra_scopes);

        // Look up the full OAuth config from the discovery registry.
        let oauth_config = rtsk::discovery::registry::oauth_config_for_provider(&provider_id);

        // For built-in providers, we can resolve endpoints synchronously.
        // For generic OIDC providers (oidc:https://...), we need to
        // re-discover endpoints from the issuer URL at runtime.
        let resolved = match oauth_config {
            Some(rtsk::discovery::types::AuthMethod::OAuth2 {
                auth_url,
                token_url,
                scopes,
                use_pkce,
                ..
            }) => {
                let scopes = if provider_id == "microsoft_graph" {
                    graph_scopes(
                        scopes,
                        self.reauth_account_id.is_some(),
                        &extras,
                        self.graph_feature,
                    )
                } else {
                    scopes
                };
                Some((auth_url, token_url, scopes, use_pkce))
            }
            _ => None,
        };

        // If not in registry and not an OIDC provider, fall back to password.
        let oidc_issuer = if resolved.is_none() {
            if let Some(issuer) = provider_id.strip_prefix("oidc:") {
                Some(issuer.to_string())
            } else {
                self.step = AddAccountStep::PasswordAuth;
                self.error = Some(
                    t!(
                        "account_setup.error.no_oauth_config",
                        provider = provider_id
                    )
                    .into_owned(),
                );
                return Task::none();
            }
        } else {
            None
        };

        self.step = AddAccountStep::OAuthWaiting;
        self.error = None;
        self.admin_consent = resolved.as_ref().and_then(|(_, _, scopes, _)| {
            admin_consent_target(
                &self.email,
                &provider_id,
                &client_id,
                &consent_scopes(&merge_scopes(scopes, &extras), self.mailbox_access),
            )
        });
        self.admin_consent_running = false;
        self.show_microsoft_help = false;
        let generation = self.generation.next();
        let provider_id_clone = provider_id.clone();
        let initial_client_id = client_id.clone();

        let Some(client) = self.service_client.as_ref().cloned() else {
            self.error = Some(t!("account_setup.error.service_not_ready").into_owned());
            return Task::none();
        };
        let reauth_account_id = self.reauth_account_id.clone();
        let expected_email = self.email.clone();
        let mailbox_access = self.mailbox_access;
        let task = Task::perform(
            async move {
                // Resolve endpoints: either from the registry (built-in
                // providers - Gmail / Microsoft 365) or from OIDC
                // discovery against a user-supplied issuer URL.
                //
                // We carry `registration_endpoint` through the OIDC
                // discovery path so a downstream RFC 7591 dynamic
                // registration attempt can use it. Registry-resolved
                // providers don't get dyn-registration; their client IDs
                // are baked in.
                let (
                    auth_url,
                    token_url,
                    scopes,
                    use_pkce,
                    registration_endpoint,
                    supports_public_client,
                ) = if let Some(r) = resolved {
                    (r.0, r.1, r.2, r.3, None, true)
                } else if let Some(issuer) = oidc_issuer {
                    let endpoints = rtsk::discovery::oidc::probe_issuer(&issuer)
                        .await
                        .ok_or_else(|| {
                            t!("account_setup.error.oidc_discovery_failed", issuer = issuer)
                                .into_owned()
                        })?;
                    (
                        endpoints.auth_url,
                        endpoints.token_url,
                        endpoints.scopes,
                        endpoints.supports_pkce_s256,
                        endpoints.registration_endpoint,
                        endpoints.supports_public_client,
                    )
                } else {
                    return Err::<Result<OAuthSuccess, String>, String>(
                        t!("account_setup.error.no_oauth_config_available").into_owned(),
                    );
                };

                // RFC 7591 dynamic registration: when the user didn't
                // provide a client_id and the IdP advertised a
                // registration endpoint, register Courly as a public
                // client and use the resulting credentials.
                let (resolved_client_id, resolved_client_secret) = if initial_client_id.is_empty() {
                    if let Some(endpoint) = registration_endpoint.as_deref() {
                        if !supports_public_client {
                            return Err::<Result<OAuthSuccess, String>, String>(
                                t!("account_setup.error.no_public_clients").into_owned(),
                            );
                        }
                        let scope = scopes.join(" ");
                        let req = rtsk::discovery::dyn_registration::public_client_request(
                            OAUTH_REDIRECT_URI,
                            &scope,
                        );
                        match rtsk::discovery::dyn_registration::register(endpoint, &req).await {
                            Some(registered) => {
                                log::info!(
                                    "OAuth: dyn-registered client_id={} for {}",
                                    registered.client_id,
                                    provider_id_clone,
                                );
                                (registered.client_id, registered.client_secret)
                            }
                            None => {
                                return Err::<Result<OAuthSuccess, String>, String>(
                                    t!("account_setup.error.dyn_registration_failed").into_owned(),
                                );
                            }
                        }
                    } else {
                        return Err::<Result<OAuthSuccess, String>, String>(
                            t!("account_setup.error.no_registration_endpoint").into_owned(),
                        );
                    }
                } else {
                    (initial_client_id, desktop_secret)
                };

                let merged_scopes = merge_scopes(&scopes, &extras);
                let provider_id_for_success = provider_id_clone.clone();
                let client_id_for_success = resolved_client_id.clone();
                let client_secret_for_success = resolved_client_secret.clone();
                let result = run_capture_then_exchange(
                    &client,
                    OauthCaptureConfig {
                        provider_id: provider_id_clone,
                        auth_url,
                        token_url,
                        scopes: merged_scopes,
                        user_info_url: (provider_id_for_success == "google")
                            .then(|| rtsk::oauth::GOOGLE_USERINFO_URL.to_owned()),
                        use_pkce,
                        client_id: resolved_client_id,
                        client_secret: resolved_client_secret,
                        expected_email,
                        mailbox_access,
                    },
                    reauth_account_id,
                )
                .await
                .map(|ack| {
                    let access_token = ack
                        .access_token
                        .map(service_api::RedactedString::into_inner)
                        .unwrap_or_default();
                    OAuthSuccess {
                        access_token,
                        refresh_token: ack
                            .refresh_token
                            .map(service_api::RedactedString::into_inner),
                        token_expires_at: ack.token_expires_at,
                        user_email: ack.email,
                        user_name: ack.display_name.unwrap_or_default(),
                        oauth_provider: provider_id_for_success,
                        oauth_client_id: client_id_for_success,
                        oauth_client_secret: client_secret_for_success,
                    }
                });
                Ok(result)
            },
            move |result: Result<Result<OAuthSuccess, String>, String>| match result {
                Ok(inner) => AddAccountMessage::OAuthComplete(generation, inner),
                Err(e) => AddAccountMessage::OAuthComplete(generation, Err(e)),
            },
        );
        self.track_oauth(task)
    }

    pub(super) fn handle_oauth_success(
        &mut self,
        success: &OAuthSuccess,
    ) -> (Task<AddAccountMessage>, Option<AddAccountEvent>) {
        // Re-auth: the freshly-exchanged tokens were verified AND persisted
        // Service-side inside `oauth.exchange_code` (verify-before-persist,
        // option b). The tokens never crossed the IPC - the ack carried no
        // token fields, so there is nothing for the app to verify or write.
        // Dispatch the synthetic ReauthTokensSaved so the wizard completes.
        if self.reauth_account_id.is_some() {
            let generation = self.generation.next();
            let _ = success;
            return (
                Task::done(AddAccountMessage::ReauthTokensSaved(generation, Ok(()))),
                None,
            );
        }

        let Some(client) = self.service_client.as_ref().cloned() else {
            self.error = Some(t!("account_setup.error.service_not_ready").into_owned());
            return (Task::none(), None);
        };
        self.step = AddAccountStep::Validating;
        self.error = None;
        let generation = self.generation.next();
        let params = self.verify_oauth_params(success);
        let task_success = success.clone();
        (
            Task::perform(
                async move {
                    let result = client
                        .verify_account(params)
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|ack| {
                            if ack.ok {
                                Ok(())
                            } else {
                                Err(super::verify_failure_text(ack))
                            }
                        });
                    (generation, task_success, result)
                },
                |(g, success, result)| {
                    AddAccountMessage::OAuthValidationComplete(g, success, result)
                },
            ),
            None,
        )
    }

    fn verify_oauth_params(&self, success: &OAuthSuccess) -> service_api::VerifyAccountParams {
        use super::state::ManualProvider;
        let oidc_imap = matches!(
            self.manual_config.selected_provider,
            Some(ManualProvider::CustomOidcImap)
        );
        let oidc_jmap = matches!(
            self.manual_config.selected_provider,
            Some(ManualProvider::CustomOidcJmap)
        );
        service_api::VerifyAccountParams {
            provider: self.resolved_provider.clone(),
            email: self.email.clone(),
            imap_host: oidc_imap.then(|| self.auth_state.imap_host.clone()),
            imap_port: oidc_imap
                .then(|| self.auth_state.imap_port.parse().ok())
                .flatten(),
            imap_security: oidc_imap
                .then(|| self.auth_state.imap_security.to_db_string().to_string()),
            username: oidc_imap.then(|| self.auth_state.username.clone()),
            imap_password: None,
            accept_invalid_certs: oidc_imap && self.auth_state.accept_invalid_certs,
            access_token: Some(service_api::RedactedString::new(
                success.access_token.clone(),
            )),
            jmap_url: oidc_jmap.then(|| self.manual_config.jmap_url.clone()),
        }
    }

    pub(super) fn handle_retry_oauth(
        &mut self,
    ) -> (Task<AddAccountMessage>, Option<AddAccountEvent>) {
        // Re-auth mode: re-run using stored provider info
        if self.reauth_account_id.is_some() {
            self.error = None;
            // Look up auth info again for the retry
            let aid = self.reauth_account_id.clone().unwrap_or_default();
            let auth_info = self.db.get_account_auth_info(&aid);
            match auth_info {
                Ok(info) => {
                    let task = self.start_reauth_oauth(
                        info.oauth_provider.as_deref(),
                        info.oauth_client_id.as_deref(),
                        info.oauth_extra_scopes.as_deref(),
                    );
                    return (task, None);
                }
                Err(e) => {
                    self.error = Some(
                        t!("account_setup.error.account_lookup_failed", error = e).into_owned(),
                    );
                    return (Task::none(), None);
                }
            }
        }

        // An explicitly selected Microsoft account may have no discovery
        // result. Retry the same Graph flow, including after approval.
        if self.resolved_provider == "graph"
            && self.manual_config.selected_provider
                == Some(super::state::ManualProvider::Microsoft365)
        {
            return self.handle_submit_manual_config();
        }

        // Re-run the OAuth flow using the stored discovery config
        let config = match &self.discovery {
            Some(c) => c.clone(),
            None => return (Task::none(), None),
        };
        let idx = self.selected_option.unwrap_or(0);
        let Some(option) = config.options.get(idx) else {
            return (Task::none(), None);
        };
        self.error = None;
        self.proceed_to_auth(option)
    }

    /// Stop the sign-in and have an administrator approve Courly for the
    /// organisation; the sign-in starts again once they have.
    pub(super) fn handle_request_admin_consent(
        &mut self,
    ) -> (Task<AddAccountMessage>, Option<AddAccountEvent>) {
        if !self.show_microsoft_help || self.admin_consent_running {
            return (Task::none(), None);
        }
        let Some(target) = self.admin_consent.clone() else {
            return (Task::none(), None);
        };
        self.error = None;
        self.admin_consent_running = true;
        let generation = self.generation.next();
        let task = Task::perform(
            async move {
                let open_url = |url: &str| -> Result<(), String> { open_browser_url(url) };
                rtsk::oauth::run_microsoft_admin_consent_flow(
                    &target.tenant,
                    &target.client_id,
                    &target.scopes,
                    &open_url,
                )
                .await
            },
            move |result| AddAccountMessage::AdminConsentDone(generation, result),
        );
        (self.track_oauth(task), None)
    }

    pub(super) fn handle_admin_consent_done(
        &mut self,
        result: Result<(), String>,
    ) -> (Task<AddAccountMessage>, Option<AddAccountEvent>) {
        self.admin_consent_running = false;
        match result {
            Ok(()) => self.handle_retry_oauth(),
            Err(error) => {
                self.error =
                    Some(t!("account_setup.admin_consent_failed", error = error).into_owned());
                (Task::none(), None)
            }
        }
    }

    pub(super) fn view_oauth_waiting(&self) -> Element<'_, AddAccountMessage> {
        let mut col = column![]
            .spacing(SPACE_XS)
            .align_x(Alignment::Center)
            .width(Length::Fill);

        let heading = if self.admin_consent_running {
            t!("account_setup.admin_consent_in_browser")
        } else if self.reauth_account_id.is_some() {
            t!("account_setup.reauthenticate_in_browser")
        } else {
            t!("account_setup.complete_sign_in_in_browser")
        };

        col = col.push(
            text(heading)
                .size(TEXT_HEADING)
                .style(text::base)
                .font(iced::Font {
                    weight: iced::font::Weight::Bold,
                    ..font::text()
                }),
        );

        // Show the account email for re-auth context
        if self.reauth_account_id.is_some() {
            col = col.push(text(&self.email).size(TEXT_LG).style(text::secondary));
        }
        col = col.push(Space::new().height(SPACE_MD));
        match &self.admin_consent {
            Some(target) if self.admin_consent_running => {
                col = col.push(
                    text(t!(
                        "account_setup.admin_consent_waiting",
                        domain = target.tenant
                    ))
                    .size(TEXT_LG)
                    .style(text::secondary)
                    .align_x(Alignment::Center),
                );
            }
            _ => {
                col = col.push(
                    text(t!("account_setup.waiting_for_authorization"))
                        .size(TEXT_LG)
                        .style(text::secondary),
                );
            }
        }
        if self.admin_consent.is_some() && !self.admin_consent_running {
            col = col.push(Space::new().height(SPACE_MD));
            if self.show_microsoft_help {
                col = col.push(
                    text(t!("account_setup.admin_consent_hint"))
                        .size(TEXT_SM)
                        .style(text::secondary)
                        .align_x(Alignment::Center),
                );
                col = col.push(ghost_button(
                    t!("account_setup.admin_consent_request"),
                    AddAccountMessage::RequestAdminConsent,
                ));
            } else {
                col = col.push(ghost_button(
                    t!("account_setup.microsoft_help"),
                    AddAccountMessage::ShowMicrosoftHelp,
                ));
            }
        }

        if let Some(ref err) = self.error {
            col = col.push(Space::new().height(SPACE_SM));
            col = col.push(text(err.as_str()).size(TEXT_SM).style(text::danger));
            col = col.push(Space::new().height(SPACE_SM));
            col = col.push(primary_button(
                t!("account_setup.retry"),
                AddAccountMessage::RetryOAuth,
            ));
        }

        col = col.push(Space::new().height(SPACE_LG));
        col = col.push(ghost_button(
            t!("account_setup.cancel"),
            AddAccountMessage::CancelOAuth,
        ));

        col.into()
    }
}

/// New accounts start with mail only. Previously granted features are
/// requested together so the new Graph token keeps working for them all.
pub(super) const MAIL: &[&str] = &[
    "Mail.ReadWrite",
    "Mail.Send",
    "User.Read",
    "openid",
    "profile",
    "email",
    "offline_access",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphFeature {
    Calendar,
    Contacts,
    Directory,
    Shared,
    Files,
    Preferences,
}

impl GraphFeature {
    pub fn scopes(self) -> &'static [&'static str] {
        match self {
            Self::Calendar => &["Calendars.ReadWrite"],
            Self::Contacts => &["Contacts.ReadWrite"],
            Self::Directory => &["User.ReadBasic.All"],
            Self::Shared => &["Mail.ReadWrite.Shared", "Mail.Send.Shared"],
            Self::Files => &["Files.ReadWrite"],
            Self::Preferences => &["MailboxSettings.ReadWrite"],
        }
    }
}

fn graph_scopes(
    configured: Vec<String>,
    existing: bool,
    saved: &[String],
    feature: Option<GraphFeature>,
) -> Vec<String> {
    // Older accounts predate the per-account grant record.
    let mut scopes = if existing && !saved.iter().any(|scope| scope == "Mail.ReadWrite") {
        configured
    } else {
        MAIL.iter().map(|scope| (*scope).to_owned()).collect()
    };
    for permission in feature.into_iter().flat_map(GraphFeature::scopes) {
        if !scopes.iter().any(|scope| scope == permission) {
            scopes.push((*permission).to_owned());
        }
    }
    merge_scopes(&scopes, saved)
}

/// The scopes a Microsoft sign-in asks the user to approve: `scopes`, plus
/// Exchange's IMAP permission when `mailbox_access` is on. Only for the
/// approval screen; the token is still requested for `scopes` alone.
pub(super) fn consent_scopes(scopes: &[String], mailbox_access: bool) -> Vec<String> {
    let imap = [rtsk::oauth::MICROSOFT_MAILBOX_IMAP_SCOPE.to_string()];
    let extra: &[String] = if mailbox_access { &imap } else { &[] };
    merge_scopes(scopes, extra)
}

/// Microsoft 365 work addresses only: personal Outlook addresses have no
/// administrator, and their domains are in the provider registry.
pub(super) fn admin_consent_target(
    email: &str,
    provider_id: &str,
    client_id: &str,
    scopes: &[String],
) -> Option<AdminConsentTarget> {
    if provider_id != "microsoft_graph" {
        return None;
    }
    let domain = email.rsplit_once('@')?.1.trim().to_ascii_lowercase();
    if domain.is_empty() || !rtsk::discovery::registry::lookup(&domain).is_empty() {
        return None;
    }
    Some(AdminConsentTarget {
        tenant: domain,
        client_id: client_id.to_owned(),
        scopes: scopes.to_vec(),
    })
}

/// Parse the space-separated `oauth_extra_scopes` DB column into a vector.
///
/// Empty / whitespace-only input returns an empty vector. RFC 6749 §3.3
/// scope names cannot contain whitespace, so splitting on whitespace is
/// safe and matches the OAuth wire format.
pub(super) fn parse_extra_scopes(raw: Option<&str>) -> Vec<String> {
    raw.map(|s| s.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default()
}

/// Merge negotiated OAuth scopes with extras, preserving order and
/// deduplicating. Negotiated scopes keep their original order; extras
/// not already present are appended in input order.
pub(super) fn merge_scopes(negotiated: &[String], extras: &[String]) -> Vec<String> {
    let mut merged: Vec<String> = negotiated.to_vec();
    for s in extras {
        if !merged.iter().any(|existing| existing == s) {
            merged.push(s.clone());
        }
    }
    merged
}

/// Return a usable client_id for an OIDC provider, registering one via
/// RFC 7591 dynamic client registration when none is provided and the
/// discovery document advertised a `registration_endpoint`.
///
/// Returns `None` when:
/// - the provided client_id is non-empty (caller already has one, no
///   registration needed) - caller should use the original.
/// - the discovery document has no `registration_endpoint`.
/// - the provider doesn't support public clients (no `none` auth method).
/// - the registration request itself failed (network, parse, etc.).
///
/// Returns `Some(client)` on a successful registration. Callers should
/// persist `client.client_id` (and `client.client_secret` if any) onto
/// the account row before continuing with the auth flow.
///
/// This helper is not invoked by any current code path - the wizard
/// surface for a "Custom OIDC" provider that would need it is gated on
/// the widget-definition work tracked in `docs/focus/problem-statement.md`.
/// It exists so the future wizard call site has one helper to reach for.
#[allow(dead_code)]
pub(super) async fn resolve_or_register_client(
    endpoints: &rtsk::discovery::oidc::OidcEndpoints,
    provided_client_id: &str,
    redirect_uri: &str,
) -> Option<rtsk::discovery::dyn_registration::RegisteredClient> {
    if !provided_client_id.is_empty() {
        return None;
    }
    let endpoint = endpoints.registration_endpoint.as_deref()?;
    if !endpoints.supports_public_client {
        log::debug!(
            "dyn_registration: skipping for {} - provider does not support public clients",
            endpoints.issuer_url
        );
        return None;
    }
    let scope = endpoints.scopes.join(" ");
    let request = rtsk::discovery::dyn_registration::public_client_request(redirect_uri, &scope);
    rtsk::discovery::dyn_registration::register(endpoint, &request).await
}

#[cfg(target_os = "macos")]
pub(crate) fn configured_google_client(saved_id: Option<&str>) -> (String, Option<String>) {
    use rtsk::oauth::google_mac::{LEGACY_CLIENT_ID, NATIVE_CLIENT_ID};
    // Only migrate at interactive sign-in, never during a background refresh.
    let saved = saved_id.map(str::trim).filter(|id| *id != LEGACY_CLIENT_ID);
    google_desktop_client(saved, Some(NATIVE_CLIENT_ID), None)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn configured_google_client(saved_id: Option<&str>) -> (String, Option<String>) {
    let configured_id = option_env!("COURLY_GOOGLE_CLIENT_ID")
        .map(str::to_owned)
        .or_else(|| std::env::var("COURLY_GOOGLE_CLIENT_ID").ok());
    let configured_secret = option_env!("COURLY_GOOGLE_CLIENT_SECRET")
        .map(str::to_owned)
        .or_else(|| std::env::var("COURLY_GOOGLE_CLIENT_SECRET").ok());
    google_desktop_client(
        saved_id,
        configured_id.as_deref(),
        configured_secret.as_deref(),
    )
}

fn google_desktop_client(
    saved_id: Option<&str>,
    configured_id: Option<&str>,
    configured_secret: Option<&str>,
) -> (String, Option<String>) {
    let configured = configured_id.unwrap_or_default().trim();
    let id = saved_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or(configured);
    let secret = configured_secret
        .map(str::trim)
        .filter(|value| !value.is_empty() && !id.is_empty() && id == configured)
        .map(str::to_owned);
    (id.to_owned(), secret)
}

pub(super) fn resolve_client_id(provider_id: &str) -> String {
    match provider_id {
        "microsoft" | "microsoft_graph" => rtsk::oauth::MICROSOFT_DEFAULT_CLIENT_ID.to_string(),
        _ => String::new(),
    }
}

/// Phase 6b: provider config the UI ships with the captured auth
/// code. Mirrors `OAuthProviderAuthorizationRequest` so today's
/// userinfo dispatch (Microsoft hard-coded URL vs `user_info_url`)
/// keys on `provider_id` exactly as it did pre-Phase-6b.
///
/// `client_secret` is sensitive; the manual `Debug` impl prints
/// `<redacted>` so log lines that capture this struct don't leak
/// it. Wire transport already wraps the value in `RedactedString`;
/// this keeps UI-side debug printing consistent with that policy.
#[derive(Clone)]
pub(super) struct OauthCaptureConfig {
    pub provider_id: String,
    pub auth_url: String,
    pub token_url: String,
    pub scopes: Vec<String>,
    pub user_info_url: Option<String>,
    pub use_pkce: bool,
    pub client_id: String,
    pub client_secret: Option<String>,
    /// Address being added or reconnected.
    pub expected_email: String,
    /// Also ask a Microsoft mailbox for IMAP access (consent only).
    pub mailbox_access: bool,
}

impl std::fmt::Debug for OauthCaptureConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OauthCaptureConfig")
            .field("provider_id", &self.provider_id)
            .field("auth_url", &self.auth_url)
            .field("token_url", &self.token_url)
            .field("scopes", &self.scopes)
            .field("user_info_url", &self.user_info_url)
            .field("use_pkce", &self.use_pkce)
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "<redacted>"),
            )
            .field("expected_email", &self.expected_email)
            .field("mailbox_access", &self.mailbox_access)
            .finish()
    }
}

/// Phase 6b: capture the OAuth auth code locally, then ship it
/// Service-side via `oauth.exchange_code`. Two-IPCs-pragmatic shape
/// (see `service/src/handlers/oauth.rs`): the Service runs the
/// token-endpoint + userinfo round-trips and either returns the
/// tokens (initial create; UI proceeds to Identity +
/// `account.create`) or persists the tokens onto the existing row
/// (re-auth, when `reauth_account_id` is set).
pub(super) async fn run_capture_then_exchange(
    client: &crate::service_client::ServiceClient,
    config: OauthCaptureConfig,
    reauth_account_id: Option<String>,
) -> Result<service_api::OauthExchangeCodeAck, String> {
    let request = rtsk::oauth::OAuthProviderAuthorizationRequest {
        provider_id: config.provider_id.clone(),
        auth_url: config.auth_url,
        token_url: config.token_url.clone(),
        scopes: config.scopes.clone(),
        user_info_url: config.user_info_url.clone(),
        use_pkce: config.use_pkce,
        client_id: config.client_id.clone(),
        client_secret: config.client_secret.clone(),
    };
    let provider = rtsk::oauth::GenericOAuthProvider::from_request(request);
    let open_url = |url: &str| -> Result<(), String> { open_browser_url(url) };
    let mut auth_request = <rtsk::oauth::GenericOAuthProvider as rtsk::oauth::OAuthIdentityProvider>::authorization_request(&provider);
    // Consent only: the code below is redeemed with `config.scopes`, which
    // stay Graph's, because a token request may name a single resource.
    if config.provider_id == "microsoft_graph" {
        auth_request.scopes = consent_scopes(&auth_request.scopes, config.mailbox_access);
    }
    let expected_email = Some(config.expected_email.trim().to_string()).filter(|e| !e.is_empty());
    if let Some(expected) = &expected_email {
        match config.provider_id.as_str() {
            "microsoft_graph" => {
                hint_microsoft_account(&mut auth_request.extra_auth_params, expected);
            }
            "google" => auth_request
                .extra_auth_params
                .push(("login_hint".to_owned(), expected.clone())),
            _ => {}
        }
    }
    let auth = rtsk::oauth::run_oauth_authorization_flow(auth_request, &open_url)
        .await
        .map_err(oauth_error)?;

    let params = service_api::OauthExchangeCodeParams {
        provider_id: config.provider_id,
        token_url: config.token_url,
        scopes: config.scopes,
        user_info_url: config.user_info_url,
        use_pkce: config.use_pkce,
        client_id: config.client_id,
        client_secret: config.client_secret.map(service_api::RedactedString::new),
        redirect_uri: auth.redirect_uri,
        code: service_api::RedactedString::new(auth.code),
        code_verifier: auth.code_verifier,
        reauth_account_id,
        expected_email: expected_email.clone(),
    };
    let ack = client
        .exchange_oauth_code(params)
        .await
        .map_err(|e| oauth_error(e.to_string()))?;
    if ack.wrong_identity {
        return Err(t!(
            "account_setup.error.wrong_identity",
            signed_in = ack.email,
            expected = expected_email.unwrap_or_default()
        )
        .into_owned());
    }
    Ok(ack)
}

/// Sends Microsoft straight to `address`: a `prompt` would make it show its
/// account picker even though it already knows which account is meant.
fn hint_microsoft_account(params: &mut Vec<(String, String)>, address: &str) {
    params.retain(|(key, _)| key != "prompt");
    params.push(("login_hint".to_string(), address.to_string()));
}

pub(crate) fn oauth_error(message: String) -> String {
    #[cfg(target_os = "macos")]
    {
        use rtsk::oauth::google_mac;
        if message.ends_with(google_mac::DENIED) {
            return t!("account_setup.error.google_cancelled").into_owned();
        }
        if message.ends_with(google_mac::TIMEOUT) {
            return t!("account_setup.error.google_timeout").into_owned();
        }
        if message.ends_with(google_mac::OFFLINE) {
            return t!("account_setup.error.google_offline").into_owned();
        }
        if message.ends_with(google_mac::INVALID) {
            return t!("account_setup.error.google_unavailable").into_owned();
        }
    }
    message
}

pub(crate) fn open_browser_url(url: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map_err(|e| t!("account_setup.error.open_browser_failed", error = e).into_owned())?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(url)
            .spawn()
            .map_err(|e| t!("account_setup.error.open_browser_failed", error = e).into_owned())?;
    }
    #[cfg(target_os = "windows")]
    {
        crate::windows_open::browser(url)
            .map_err(|e| t!("account_setup.error.open_browser_failed", error = e).into_owned())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn google_native_sign_in_migrates_only_courly_accounts() {
        use rtsk::oauth::google_mac::{LEGACY_CLIENT_ID, NATIVE_CLIENT_ID};
        for id in [
            None,
            Some(" "),
            Some(LEGACY_CLIENT_ID),
            Some(NATIVE_CLIENT_ID),
        ] {
            assert_eq!(
                configured_google_client(id),
                (NATIVE_CLIENT_ID.to_owned(), None)
            );
        }
        assert_eq!(
            configured_google_client(Some("custom")),
            ("custom".to_owned(), None)
        );
    }

    #[test]
    fn google_desktop_credentials_are_bound_to_the_configured_client() {
        let configured = Some("desktop");
        let secret = Some("fixture");
        for saved in [None, Some("desktop"), Some("  "), Some(" desktop ")] {
            let (id, value) = google_desktop_client(saved, configured, secret);
            assert_eq!(id, "desktop");
            assert_eq!(value.as_deref(), secret);
        }
        let (id, value) = google_desktop_client(Some("custom"), configured, secret);
        assert_eq!(id, "custom");
        assert!(value.is_none());
        assert!(google_desktop_client(None, None, secret).1.is_none());
        assert!(
            google_desktop_client(Some("custom"), None, secret)
                .1
                .is_none()
        );
    }

    #[test]
    fn a_known_address_skips_microsofts_account_picker() {
        let mut params = vec![
            ("prompt".to_string(), "select_account".to_string()),
            ("response_mode".to_string(), "query".to_string()),
        ];
        hint_microsoft_account(&mut params, "jo@example.org");
        assert_eq!(
            params,
            vec![
                ("response_mode".to_string(), "query".to_string()),
                ("login_hint".to_string(), "jo@example.org".to_string()),
            ]
        );
    }

    #[test]
    fn progressive_consent_retains_prior_grants_and_legacy_accounts() {
        let old = v(&[
            "Mail.ReadWrite",
            "Calendars.ReadWrite",
            "Mail.Send.Shared",
            "Files.ReadWrite",
        ]);
        let mail = super::graph_scopes(old.clone(), false, &[], None);
        assert!(mail.iter().any(|s| s == "Mail.Send"));
        assert!(
            !mail.iter().any(|s| s.contains("Shared")
                || s.starts_with("Files")
                || s.starts_with("Calendars"))
        );
        let calendar = super::graph_scopes(
            old.clone(),
            true,
            &mail,
            Some(super::GraphFeature::Calendar),
        );
        let next = super::graph_scopes(
            old.clone(),
            true,
            &calendar,
            Some(super::GraphFeature::Files),
        );
        assert!(calendar.iter().all(|s| next.contains(s)));
        assert_eq!(next.len(), mail.len() + 2);
        assert_eq!(super::graph_scopes(old.clone(), true, &[], None), old);
    }

    #[test]
    fn only_mailbox_moves_add_exchange_imap_to_the_graph_grant() {
        let graph = v(&["Mail.ReadWrite", "Mail.Send", "offline_access"]);
        let imap = rtsk::oauth::MICROSOFT_MAILBOX_IMAP_SCOPE;
        assert_eq!(consent_scopes(&graph, false), graph);
        let moves = consent_scopes(&graph, true);
        assert_eq!(moves.last().map(String::as_str), Some(imap));
        assert_eq!(consent_scopes(&moves, true), moves);
    }

    #[test]
    fn only_microsoft_365_work_addresses_can_ask_an_administrator() {
        let scopes = v(&["Mail.ReadWrite"]);
        let target = admin_consent_target("Jo@Example.org", "microsoft_graph", "id", &scopes)
            .expect("work address");
        assert_eq!(target.tenant, "example.org");
        assert_eq!(target.scopes, scopes);
        assert!(admin_consent_target("jo@outlook.com", "microsoft_graph", "id", &scopes).is_none());
        assert!(admin_consent_target("jo@example.org", "google", "id", &scopes).is_none());
        assert!(admin_consent_target("jo", "microsoft_graph", "id", &scopes).is_none());
    }

    #[test]
    fn parse_extra_scopes_none_or_empty() {
        assert!(parse_extra_scopes(None).is_empty());
        assert!(parse_extra_scopes(Some("")).is_empty());
        assert!(parse_extra_scopes(Some("   ")).is_empty());
    }

    #[test]
    fn parse_extra_scopes_splits_whitespace() {
        assert_eq!(parse_extra_scopes(Some("a b c")), v(&["a", "b", "c"]));
        // Multiple spaces / tabs / mixed whitespace
        assert_eq!(
            parse_extra_scopes(Some("a\tb  c\n d")),
            v(&["a", "b", "c", "d"])
        );
    }

    #[test]
    fn merge_scopes_empty_extras_returns_negotiated() {
        assert_eq!(
            merge_scopes(&v(&["openid", "email"]), &[]),
            v(&["openid", "email"])
        );
    }

    #[test]
    fn merge_scopes_appends_disjoint_extras() {
        assert_eq!(
            merge_scopes(&v(&["openid"]), &v(&["offline_access"])),
            v(&["openid", "offline_access"])
        );
    }

    #[test]
    fn merge_scopes_dedups_overlap() {
        // "openid" present in both - extras don't double it.
        assert_eq!(
            merge_scopes(&v(&["openid", "email"]), &v(&["openid", "profile"])),
            v(&["openid", "email", "profile"])
        );
    }

    #[test]
    fn merge_scopes_preserves_negotiated_order() {
        assert_eq!(
            merge_scopes(&v(&["c", "a", "b"]), &v(&["d", "a"])),
            v(&["c", "a", "b", "d"])
        );
    }

    #[test]
    fn merge_scopes_empty_negotiated_uses_extras() {
        assert_eq!(
            merge_scopes(&[], &v(&["custom:scope"])),
            v(&["custom:scope"])
        );
    }
}
