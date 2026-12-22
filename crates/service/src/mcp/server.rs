//! The listener: stateless Streamable HTTP on 127.0.0.1, one path, three
//! gates before a request reaches the MCP layer.
//!
//! 1. Path: only `/mcp` exists.
//! 2. Host: the header must name this loopback listener. A web page that
//!    rebinds its own domain to 127.0.0.1 still sends its domain as Host and
//!    is refused before the token is even looked at.
//! 3. Token: `Authorization: Bearer <token>`, one of the accesses
//!    (`access.rs`). Its access names the agent in the action log.
//!
//! `rmcp` checks Host a second time with its own allow-list.

use std::convert::Infallible;
use std::sync::{Arc, Weak};

use bytes::Bytes;
use http_body_util::{BodyExt as _, Full, combinators::BoxBody};
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, Implementation, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use rmcp::{ErrorData, RoleServer, ServerHandler};
use tokio_util::sync::CancellationToken;
use tower_service::Service as _;

use super::access::{Holder, Registry};
use super::{MCP_PATH, catalog, token, tools};
use crate::boot::BootSharedState;

type HttpBody = BoxBody<Bytes, Infallible>;

/// Whether a `Host` header names this listener: `127.0.0.1` or `localhost`,
/// alone or with the port we are bound to.
pub(crate) fn host_allowed(host: Option<&str>, port: u16) -> bool {
    let Some(host) = host else {
        return false;
    };
    let (name, given_port) = match host.rsplit_once(':') {
        Some((name, digits)) => match digits.parse::<u16>() {
            Ok(given) => (name, Some(given)),
            Err(_) => return false,
        },
        None => (host, None),
    };
    let loopback = name == "127.0.0.1" || name.eq_ignore_ascii_case("localhost");
    loopback && given_port.is_none_or(|given| given == port)
}

fn plain(status: StatusCode, body: &'static str) -> Response<HttpBody> {
    let mut response = Response::new(Full::new(Bytes::from_static(body.as_bytes())).boxed());
    *response.status_mut() = status;
    response
}

/// The response a request gets before the MCP layer, or who sent it.
fn gate(
    request: &Request<hyper::body::Incoming>,
    accesses: &Registry,
    port: u16,
) -> Result<(Holder, bool), Box<Response<HttpBody>>> {
    if request.uri().path() != MCP_PATH {
        return Err(Box::new(plain(StatusCode::NOT_FOUND, "")));
    }
    let host = request
        .headers()
        .get(hyper::header::HOST)
        .and_then(|value| value.to_str().ok());
    if !host_allowed(host, port) {
        return Err(Box::new(plain(
            StatusCode::FORBIDDEN,
            r#"{"error":"host not allowed"}"#,
        )));
    }
    let authorization = request
        .headers()
        .get(hyper::header::AUTHORIZATION)
        .map(hyper::header::HeaderValue::as_bytes);
    token::bearer(authorization)
        .and_then(|token| accesses.check(token))
        .ok_or_else(|| {
            Box::new(plain(
                StatusCode::UNAUTHORIZED,
                r#"{"error":"unauthorized"}"#,
            ))
        })
}

#[derive(Clone)]
struct CourlyMcp {
    /// Weak so a running listener never keeps the Service state alive past
    /// shutdown.
    boot_state: Weak<BootSharedState>,
}

impl ServerHandler for CourlyMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("courly", env!("CARGO_PKG_VERSION")))
            .with_instructions(catalog::INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(catalog::mcp_tools()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let Some(boot_state) = self.boot_state.upgrade() else {
            return Ok(
                tools::failure("Courly is shutting down. Retry once it is open again.").into(),
            );
        };
        let holder = context
            .extensions
            .get::<hyper::http::request::Parts>()
            .and_then(|parts| parts.extensions.get::<Holder>());
        let (client, access_id) = match holder {
            Some(Holder::Access { id, name }) => (name.clone(), Some(id.as_str())),
            Some(Holder::Shared) => (client_name(&context), None),
            None => {
                return Ok(tools::failure(
                    "Assistant authentication is missing. Reconnect to Courly.",
                )
                .into());
            }
        };
        let args = request.arguments.unwrap_or_default();
        Ok(
            tools::call(&boot_state, request.name.as_ref(), args, &client, access_id)
                .await
                .into(),
        )
    }
}

/// The name of an agent still on the shared token. Without a session `rmcp` only knows
/// the client when it re-sends its info with the request; otherwise the
/// User-Agent names it ("Cursor/3.26 (darwin arm64)").
fn client_name(context: &RequestContext<RoleServer>) -> String {
    let declared = context
        .peer
        .peer_info()
        .map(|info| info.client_info.name.trim().to_string())
        .filter(|name| !name.is_empty() && *name != Implementation::from_build_env().name);
    if let Some(name) = declared {
        return name;
    }
    let product = context
        .extensions
        .get::<hyper::http::request::Parts>()
        .and_then(|parts| parts.headers.get(hyper::header::USER_AGENT))
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(['/', ' ']).next())
        .unwrap_or_default();
    agent_label(product)
}

pub(crate) fn agent_label(product: &str) -> String {
    match product.to_ascii_lowercase().as_str() {
        "" => "Agent".to_string(),
        "cursor" => "Cursor".to_string(),
        "claude-code" | "claude-cli" => "Claude Code".to_string(),
        "mcp-remote" | "claude-desktop" => "Claude Desktop".to_string(),
        "codex" | "codex-cli" => "Codex".to_string(),
        _ => product.chars().take(40).collect(),
    }
}

/// Accept connections until `cancel` fires. Returning drops the listener,
/// which frees the port.
pub(crate) async fn serve(
    listener: tokio::net::TcpListener,
    boot_state: Weak<BootSharedState>,
    accesses: Arc<Registry>,
    port: u16,
    cancel: CancellationToken,
) {
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_sse_keep_alive(None)
        .with_cancellation_token(cancel.child_token());
    let handler = CourlyMcp {
        boot_state: Weak::clone(&boot_state),
    };
    let mcp: StreamableHttpService<CourlyMcp, LocalSessionManager> =
        StreamableHttpService::new(move || Ok(handler.clone()), Default::default(), config);
    loop {
        let stream = tokio::select! {
            () = cancel.cancelled() => return,
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => stream,
                Err(_) => continue,
            },
        };
        let mcp = mcp.clone();
        let accesses = Arc::clone(&accesses);
        let boot_state = Weak::clone(&boot_state);
        let service =
            hyper::service::service_fn(move |mut request: Request<hyper::body::Incoming>| {
                let mut mcp = mcp.clone();
                let accesses = Arc::clone(&accesses);
                let boot_state = Weak::clone(&boot_state);
                async move {
                    let (holder, stale) = match gate(&request, &accesses, port) {
                        Ok(admitted) => admitted,
                        Err(refusal) => return Ok::<_, Infallible>(*refusal),
                    };
                    if stale && let Some(boot_state) = boot_state.upgrade() {
                        tokio::spawn(async move { super::note_access_use(&boot_state).await });
                    }
                    request.extensions_mut().insert(holder);
                    mcp.call(request).await
                }
            });
        let connection_cancel = cancel.clone();
        tokio::spawn(async move {
            let connection = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service);
            tokio::select! {
                _ = connection => {}
                () = connection_cancel.cancelled() => {}
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_loopback_host_on_our_port_is_accepted() {
        assert!(host_allowed(Some("127.0.0.1:47831"), 47831));
        assert!(host_allowed(Some("localhost:47831"), 47831));
        assert!(host_allowed(Some("LOCALHOST:47831"), 47831));
        assert!(host_allowed(Some("127.0.0.1"), 47831));
        assert!(!host_allowed(None, 47831));
        assert!(!host_allowed(Some(""), 47831));
        assert!(!host_allowed(Some("127.0.0.1:1234"), 47831));
        assert!(!host_allowed(Some("evil.example:47831"), 47831));
        assert!(!host_allowed(Some("127.0.0.1.evil.example:47831"), 47831));
        assert!(!host_allowed(Some("localhost.evil.example"), 47831));
        assert!(!host_allowed(Some("192.168.1.10:47831"), 47831));
        assert!(!host_allowed(Some("0.0.0.0:47831"), 47831));
        assert!(!host_allowed(Some("127.0.0.1:notaport"), 47831));
    }

    #[test]
    fn known_agents_get_a_readable_name() {
        assert_eq!(agent_label("Cursor"), "Cursor");
        assert_eq!(agent_label("claude-code"), "Claude Code");
        assert_eq!(agent_label("mcp-remote"), "Claude Desktop");
        assert_eq!(agent_label("codex"), "Codex");
        assert_eq!(agent_label(""), "Agent");
        assert_eq!(agent_label("Zed"), "Zed");
        assert_eq!(agent_label(&"x".repeat(200)).chars().count(), 40);
    }
}
