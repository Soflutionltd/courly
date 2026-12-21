//! Apple Google OAuth client. The system browser returns through LaunchServices,
//! while each in-flight sign-in keeps its own state and PKCE verifier.
use super::{
    GOOGLE_AUTH_URL, OAuthAuthorizationFlow, OAuthAuthorizationRequest, build_authorization_url,
};
pub use common::google_keychain::{LEGACY_CLIENT_ID, NATIVE_CLIENT_ID};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

// Stable codes cross the service boundary. The app translates them.
pub const DENIED: &str = "courly.google.denied";
pub const TIMEOUT: &str = "courly.google.timeout";
pub const OFFLINE: &str = "courly.google.offline";
pub const INVALID: &str = "courly.google.invalid";

type Reply = Result<String, String>;
static PENDING: LazyLock<Mutex<HashMap<String, oneshot::Sender<Reply>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(super) fn redirect_uri() -> String {
    let id = common::google_keychain::NATIVE_CLIENT_ID;
    let scheme = id.split('.').rev().collect::<Vec<_>>().join(".");
    format!("{scheme}:/oauth2callback")
}

struct Pending(String);

impl Drop for Pending {
    fn drop(&mut self) {
        if let Ok(mut pending) = PENDING.lock() {
            pending.remove(&self.0);
        }
    }
}

pub(super) async fn authorize(
    mut request: OAuthAuthorizationRequest,
    open_url: &(dyn Fn(&str) -> Result<(), String> + Send + Sync),
) -> Result<OAuthAuthorizationFlow, String> {
    if request.auth_url != GOOGLE_AUTH_URL || !request.use_pkce {
        return Err(INVALID.into());
    }
    // gmail.modify already grants read and send. Drive-only sign-in never
    // asks for mailbox access.
    if request
        .scopes
        .iter()
        .any(|scope| scope == "https://www.googleapis.com/auth/gmail.modify")
    {
        request.scopes.retain(|scope| {
            !matches!(
                scope.as_str(),
                "https://www.googleapis.com/auth/gmail.readonly"
                    | "https://www.googleapis.com/auth/gmail.send"
            )
        });
    }
    request
        .extra_auth_params
        .retain(|(key, _)| key == "login_hint");
    request
        .extra_auth_params
        .push(("access_type".into(), "offline".into()));
    request
        .extra_auth_params
        .push(("prompt".into(), "select_account consent".into()));
    let redirect_uri = redirect_uri();
    let (url, code_verifier, state) = build_authorization_url(&request, &redirect_uri)?;
    let (send, receive) = oneshot::channel();
    PENDING
        .lock()
        .map_err(|_| INVALID)?
        .insert(state.clone(), send);
    let _pending = Pending(state);
    open_url(&url)?;
    let code = tokio::time::timeout(Duration::from_secs(300), receive)
        .await
        .map_err(|_| TIMEOUT)?
        .map_err(|_| DENIED)??;
    Ok(OAuthAuthorizationFlow {
        code,
        redirect_uri,
        code_verifier,
    })
}

/// Consume only the exact registered redirect with a matching, single-use state.
/// Never log or put the callback URL in an application message.
pub fn handle_callback(url: &str) -> bool {
    let Some((base, query)) = url.split_once('?') else {
        return false;
    };
    if base != redirect_uri() || url.len() > 16384 || query.contains('#') {
        return false;
    }
    let mut fields = HashMap::new();
    for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if fields.insert(name, value).is_some() {
            return false;
        }
    }
    let Some(state) = fields.get("state") else {
        return false;
    };
    let reply = match (fields.get("code"), fields.get("error")) {
        (Some(code), None) if !code.is_empty() => Ok(code.to_string()),
        (None, Some(reason)) if reason == "access_denied" => Err(DENIED.to_owned()),
        (None, Some(_)) => Err(INVALID.to_owned()),
        _ => return false,
    };
    let Ok(mut pending) = PENDING.lock() else {
        return false;
    };
    pending
        .remove(state.as_ref())
        .is_some_and(|sender| sender.send(reply).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request() -> OAuthAuthorizationRequest {
        OAuthAuthorizationRequest {
            auth_url: GOOGLE_AUTH_URL.into(),
            client_id: common::google_keychain::NATIVE_CLIENT_ID.into(),
            scopes: ["gmail.modify", "gmail.readonly", "gmail.send", "drive.file"]
                .map(|s| format!("https://www.googleapis.com/auth/{s}"))
                .into(),
            use_pkce: true,
            extra_auth_params: vec![("login_hint".into(), "person@example.org".into())],
        }
    }

    #[tokio::test]
    async fn native_google_round_trip_is_bound_to_the_browser_session() {
        let flow = super::super::run_oauth_authorization_flow(request(), &|url| {
            let url = url::Url::parse(url).expect("Google URL");
            let params: HashMap<_,_> = url.query_pairs().collect();
            assert_eq!(params["redirect_uri"], redirect_uri());
            assert_eq!(params["code_challenge_method"], "S256");
            assert_eq!(params["access_type"], "offline");
            assert_eq!(params["login_hint"], "person@example.org");
            assert!(!params.contains_key("client_secret"));
            assert_eq!(params["scope"], "https://www.googleapis.com/auth/gmail.modify https://www.googleapis.com/auth/drive.file");
            let callback = format!("{}?state={}&code=abc%2Bdef", redirect_uri(), params["state"]);
            assert!(!handle_callback(&callback.replace("/oauth2callback", "//other/oauth2callback")));
            assert!(!handle_callback(&callback.replace(params["state"].as_ref(), "unknown")));
            assert!(!handle_callback(&format!("{callback}&code=duplicate")));
            assert!(!handle_callback(&format!("{callback}&error=denied")));
            assert!(handle_callback(&callback));
            assert!(!handle_callback(&callback));
            Ok(())
        }).await.expect("authorization");
        assert_eq!(flow.code, "abc+def");
        assert!(flow.code_verifier.is_some());
    }

    #[tokio::test]
    async fn drive_can_be_cancelled_independently_of_mail() {
        let mut drive = request();
        drive.scopes.retain(|s| s.ends_with("/drive.file"));
        let denied = authorize(drive, &|url| {
            let url = url::Url::parse(url).expect("Google URL");
            let params: HashMap<_, _> = url.query_pairs().collect();
            assert!(!params["scope"].contains("gmail"));
            assert!(handle_callback(&format!(
                "{}?state={}&error=access_denied",
                redirect_uri(),
                params["state"]
            )));
            Ok(())
        })
        .await;
        assert_eq!(denied.err().as_deref(), Some(DENIED));
        let unavailable = authorize(request(), &|url| {
            let url = url::Url::parse(url).expect("Google URL");
            let params: HashMap<_, _> = url.query_pairs().collect();
            assert!(handle_callback(&format!(
                "{}?state={}&error=server_error",
                redirect_uri(),
                params["state"]
            )));
            Ok(())
        })
        .await;
        assert_eq!(unavailable.err().as_deref(), Some(INVALID));
        let mut insecure = request();
        insecure.use_pkce = false;
        assert!(
            authorize(insecure, &|_| panic!("must not open"))
                .await
                .is_err()
        );
    }
}
