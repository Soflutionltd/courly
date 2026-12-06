//! Built-in AI assistant handlers (`ai.get_config`, `ai.save_config`,
//! `ai.summarize_thread`, `ai.suggest_replies`, `ai.transform_text`).
//!
//! Strict opt-in: `ai_enabled` must explicitly be `"true"` before any
//! completion request is dispatched to a local or cloud LLM endpoint.
//! API keys are encrypted at rest via `common::crypto::encrypt_value` and
//! never returned to the UI over IPC.

use std::sync::Arc;

use async_trait::async_trait;
use llm::types::{
    AiCompleter, AiCompletionRequest, AiConfig, AiError, AiMessageInput, AiProvider,
    TextTransformType,
};
use serde_json::Value;
use service_api::{
    AiConfigSummary, AiConfigUpdateParams, AiMessageItem, AiRepliesResult, AiTextResult,
    AiTransformKind, ServiceError,
};

use crate::boot::BootSharedState;

struct ServiceAiCompleter {
    config: AiConfig,
}

#[async_trait]
impl AiCompleter for ServiceAiCompleter {
    async fn complete(&self, request: &AiCompletionRequest) -> Result<String, AiError> {
        llm::inference::complete_with_config(&self.config, request).await
    }
}

fn provider_keys(provider: AiProvider) -> (&'static str, Option<&'static str>) {
    match provider {
        AiProvider::Claude => ("claude_model", Some("claude_api_key")),
        AiProvider::OpenAi => ("openai_model", Some("openai_api_key")),
        AiProvider::Gemini => ("gemini_model", Some("gemini_api_key")),
        AiProvider::Ollama => ("ollama_model", None),
        AiProvider::Copilot => ("copilot_model", Some("copilot_api_key")),
    }
}

fn canonical_provider(raw: &str) -> AiProvider {
    match raw.trim().to_ascii_lowercase().as_str() {
        "openai" => AiProvider::OpenAi,
        "gemini" | "google" => AiProvider::Gemini,
        "ollama" | "local" => AiProvider::Ollama,
        "copilot" | "github" => AiProvider::Copilot,
        _ => AiProvider::Claude,
    }
}

fn provider_wire_name(provider: AiProvider) -> &'static str {
    match provider {
        AiProvider::Claude => "claude",
        AiProvider::OpenAi => "openai",
        AiProvider::Gemini => "gemini",
        AiProvider::Ollama => "ollama",
        AiProvider::Copilot => "copilot",
    }
}

async fn read_config_summary(
    boot_state: &Arc<BootSharedState>,
) -> Result<(AiConfigSummary, AiConfig), ServiceError> {
    let write_db = boot_state.write_db_state()?;
    let encryption_key = boot_state
        .encryption_key()
        .ok_or_else(|| ServiceError::Internal("encryption key unavailable".into()))?;

    let (enabled, provider_raw, settings_map) = write_db
        .with_read(|conn| {
            let enabled = rtsk::db::queries::get_setting(conn, "ai_enabled")
                .ok()
                .flatten()
                .as_deref()
                == Some("true");
            let provider_raw = rtsk::db::queries::get_setting(conn, "ai_provider")
                .ok()
                .flatten()
                .unwrap_or_else(|| "ollama".to_string());
            let mut map = std::collections::HashMap::new();
            for key in [
                "claude_model",
                "claude_api_key",
                "openai_model",
                "openai_api_key",
                "gemini_model",
                "gemini_api_key",
                "ollama_model",
                "ollama_server_url",
                "copilot_model",
                "copilot_api_key",
            ] {
                if let Ok(Some(val)) = rtsk::db::queries::get_setting(conn, key) {
                    map.insert(key.to_string(), val);
                }
            }
            Ok((enabled, provider_raw, map))
        })
        .await
        .map_err(ServiceError::Internal)?;

    let provider = canonical_provider(&provider_raw);
    let (model_key, api_key_setting) = provider_keys(provider);
    let model = settings_map
        .get(model_key)
        .filter(|s| !s.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| provider.default_model().to_string());
    let server_url = settings_map
        .get("ollama_server_url")
        .filter(|s| !s.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| "http://localhost:11434".to_string());

    let decrypted_key = api_key_setting.and_then(|key_name| {
        settings_map.get(key_name).and_then(|raw| {
            if raw.trim().is_empty() {
                return None;
            }
            if common::crypto::is_encrypted(raw) {
                common::crypto::decrypt_value(&encryption_key, raw).ok()
            } else {
                Some(raw.clone())
            }
        })
    });

    let summary = AiConfigSummary {
        enabled,
        provider: provider_wire_name(provider).to_string(),
        model: model.clone(),
        server_url: server_url.clone(),
        has_api_key: decrypted_key.is_some(),
    };

    let config = AiConfig {
        provider,
        model,
        api_key: decrypted_key,
        server_url: if provider == AiProvider::Ollama {
            Some(server_url)
        } else {
            None
        },
    };

    Ok((summary, config))
}

fn to_ai_inputs(messages: Vec<AiMessageItem>) -> Vec<AiMessageInput> {
    messages
        .into_iter()
        .map(|m| AiMessageInput {
            from_name: m.from_name,
            from_address: m.from_address,
            subject: m.subject,
            date: m.date,
            body_text: m.body_text,
            snippet: m.snippet,
        })
        .collect()
}

fn map_ai_error(method: &str, err: AiError) -> ServiceError {
    match err {
        AiError::NotConfigured(message) => ServiceError::InvalidParams {
            method: method.to_string(),
            message,
        },
        other => ServiceError::Internal(other.to_string()),
    }
}

pub(crate) async fn handle_get_config(
    boot_state: &Arc<BootSharedState>,
) -> Result<Value, ServiceError> {
    let (summary, _) = read_config_summary(boot_state).await?;
    serde_json::to_value(summary).map_err(|e| ServiceError::Internal(e.to_string()))
}

pub(crate) async fn handle_save_config(
    boot_state: &Arc<BootSharedState>,
    params: AiConfigUpdateParams,
) -> Result<Value, ServiceError> {
    let provider = canonical_provider(&params.provider);
    let (model_key, api_key_setting) = provider_keys(provider);
    let write_db = boot_state.write_db_state()?;
    let encryption_key = boot_state
        .encryption_key()
        .ok_or_else(|| ServiceError::Internal("encryption key unavailable".into()))?;

    let encrypted_key = match (api_key_setting, params.api_key) {
        (Some(key_name), Some(raw_key)) => {
            let trimmed = raw_key.trim();
            if trimmed.is_empty() {
                Some((key_name, String::new()))
            } else {
                let cipher = common::crypto::encrypt_value(&encryption_key, trimmed)
                    .map_err(|e| ServiceError::Internal(format!("encrypt AI key: {e}")))?;
                Some((key_name, cipher))
            }
        }
        _ => None,
    };

    let enabled_str = if params.enabled { "true" } else { "false" }.to_string();
    let provider_str = provider_wire_name(provider).to_string();
    let model_val = params.model.trim().to_string();
    let server_url_val = params.server_url.map(|u| u.trim().to_string());

    write_db
        .with_write(move |conn| {
            db::db::queries::set_setting(conn, "ai_enabled", &enabled_str)
                .map_err(|e| e.to_string())?;
            db::db::queries::set_setting(conn, "ai_provider", &provider_str)
                .map_err(|e| e.to_string())?;
            if !model_val.is_empty() {
                db::db::queries::set_setting(conn, model_key, &model_val)
                    .map_err(|e| e.to_string())?;
            }
            if let Some(url) = server_url_val
                && !url.is_empty()
            {
                db::db::queries::set_setting(conn, "ollama_server_url", &url)
                    .map_err(|e| e.to_string())?;
            }
            if let Some((key_name, val)) = encrypted_key {
                db::db::queries::set_setting(conn, key_name, &val).map_err(|e| e.to_string())?;
            }
            Ok(())
        })
        .await
        .map_err(ServiceError::Internal)?;

    let (summary, _) = read_config_summary(boot_state).await?;
    serde_json::to_value(summary).map_err(|e| ServiceError::Internal(e.to_string()))
}

async fn require_completer(
    method: &str,
    boot_state: &Arc<BootSharedState>,
) -> Result<ServiceAiCompleter, ServiceError> {
    let (summary, config) = read_config_summary(boot_state).await?;
    if !summary.enabled {
        return Err(ServiceError::InvalidParams {
            method: method.to_string(),
            message: "AI features are disabled in Settings > AI".into(),
        });
    }
    Ok(ServiceAiCompleter { config })
}

pub(crate) async fn handle_summarize_thread(
    boot_state: &Arc<BootSharedState>,
    messages: Vec<AiMessageItem>,
) -> Result<Value, ServiceError> {
    if messages.is_empty() {
        return Err(ServiceError::InvalidParams {
            method: "ai.summarize_thread".into(),
            message: "cannot summarize an empty thread".into(),
        });
    }
    let completer = require_completer("ai.summarize_thread", boot_state).await?;
    let inputs = to_ai_inputs(messages);
    let text = llm::orchestration::summarize_thread(&completer, &inputs)
        .await
        .map_err(|e| map_ai_error("ai.summarize_thread", e))?;
    serde_json::to_value(AiTextResult { text }).map_err(|e| ServiceError::Internal(e.to_string()))
}

pub(crate) async fn handle_suggest_replies(
    boot_state: &Arc<BootSharedState>,
    messages: Vec<AiMessageItem>,
) -> Result<Value, ServiceError> {
    if messages.is_empty() {
        return Err(ServiceError::InvalidParams {
            method: "ai.suggest_replies".into(),
            message: "cannot suggest replies for an empty thread".into(),
        });
    }
    let completer = require_completer("ai.suggest_replies", boot_state).await?;
    let inputs = to_ai_inputs(messages);
    let replies = llm::orchestration::generate_smart_replies(&completer, &inputs)
        .await
        .map_err(|e| map_ai_error("ai.suggest_replies", e))?;
    serde_json::to_value(AiRepliesResult { replies })
        .map_err(|e| ServiceError::Internal(e.to_string()))
}

pub(crate) async fn handle_transform_text(
    boot_state: &Arc<BootSharedState>,
    text: String,
    kind: AiTransformKind,
) -> Result<Value, ServiceError> {
    if text.trim().is_empty() {
        return Err(ServiceError::InvalidParams {
            method: "ai.transform_text".into(),
            message: "cannot transform empty text".into(),
        });
    }
    let completer = require_completer("ai.transform_text", boot_state).await?;
    let transform_type = match kind {
        AiTransformKind::Improve => TextTransformType::Improve,
        AiTransformKind::Shorten => TextTransformType::Shorten,
        AiTransformKind::Formalize => TextTransformType::Formalize,
    };
    let rewritten = llm::orchestration::transform_text(&completer, &text, transform_type)
        .await
        .map_err(|e| map_ai_error("ai.transform_text", e))?;
    serde_json::to_value(AiTextResult { text: rewritten })
        .map_err(|e| ServiceError::Internal(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_provider_parses_all_supported_names() {
        assert_eq!(canonical_provider("ollama"), AiProvider::Ollama);
        assert_eq!(canonical_provider("local"), AiProvider::Ollama);
        assert_eq!(canonical_provider("openai"), AiProvider::OpenAi);
        assert_eq!(canonical_provider("claude"), AiProvider::Claude);
        assert_eq!(canonical_provider("gemini"), AiProvider::Gemini);
        assert_eq!(canonical_provider("google"), AiProvider::Gemini);
        assert_eq!(canonical_provider("copilot"), AiProvider::Copilot);
    }

    #[test]
    fn provider_wire_name_round_trips() {
        for p in [
            AiProvider::Claude,
            AiProvider::OpenAi,
            AiProvider::Gemini,
            AiProvider::Ollama,
            AiProvider::Copilot,
        ] {
            assert_eq!(canonical_provider(provider_wire_name(p)), p);
        }
    }
}
