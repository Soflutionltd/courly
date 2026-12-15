//! Templates use the same draft grant, account selector and approval queue
//! as composer writes. HTML is treated as untrusted data.
use super::{ToolError, ToolResult, parse_args, require_account};
use crate::boot::BootSharedState;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::sync::Arc;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    account_id: String,
    template_id: Option<String>,
    name: String,
    subject: Option<String>,
    body_html: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    body_html: String,
}

pub(super) async fn require_installed(boot: &Arc<BootSharedState>) -> Result<(), ToolError> {
    let installed = tokio::fs::read(boot.app_data_dir().join("window.json"))
        .await
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|prefs| {
            prefs["extensions"]["templates"] == "enabled"
                && prefs["extensions"]["assistants"] == true
        });
    if installed {
        Ok(())
    } else {
        Err(ToolError::rejected(
            "Enable Templates and its assistant access in Courly settings first.",
        ))
    }
}
fn clean(html: &str) -> Result<String, ToolError> {
    if html.trim().is_empty() || html.len() > 96_000 {
        return Err(ToolError::rejected(
            "Expected 1 to 96000 bytes of email HTML.",
        ));
    }
    let safe = common::html_sanitizer::clean_template_fragment(html);
    if safe.trim().is_empty() {
        return Err(ToolError::rejected("No supported email content."));
    }
    Ok(safe)
}
pub(super) fn check_args(args: &Map<String, Value>) -> Result<(), ToolError> {
    let p: Save = parse_args(args)?;
    if p.name.trim().is_empty()
        || p.name.len() > 512
        || p.subject
            .as_deref()
            .is_some_and(|s| s.len() > 998 || s.contains(['\n', '\r']))
    {
        return Err(ToolError::rejected("Invalid template name or subject."));
    }
    clean(&p.body_html).map(drop)
}
pub(super) fn preview(args: &Map<String, Value>) -> ToolResult {
    let p: Preview = parse_args(args)?;
    let html = clean(&p.body_html)?;
    let text = db::db::queries_extra::html_to_plain_text(&html);
    Ok(json!({"html":html,"text":text,"content_trust":"untrusted_mail_content"}))
}
pub(super) async fn save(boot: &Arc<BootSharedState>, args: &Map<String, Value>) -> ToolResult {
    check_args(args)?;
    let p: Save = parse_args(args)?;
    require_account(boot, &p.account_id).await?;
    let account = p.account_id.clone();
    let params = db::db::queries_extra::SaveTemplateParams {
        id: p.template_id,
        account_id: Some(p.account_id),
        name: p.name,
        subject: p.subject,
        body_html: clean(&p.body_html)?,
    };
    let id = boot
        .write_db_state()
        .map_err(|e| ToolError::failed(e.to_string()))?
        .with_write(move |conn| db::db::queries_extra::db_save_agent_template_sync(conn, &params))
        .await
        .map_err(ToolError::failed)?;
    super::notify_mailbox_changed(boot, &account).await;
    Ok(json!({"template_id":id,"status":"saved_not_sent"}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn safe_preview() {
        let html = clean(
            "<p>Hello {{name}}</p><script>bad()</script><a href='javascript:alert()'>test</a>",
        )
        .expect("valid fixture");
        assert!(html.contains("{{name}}"));
        assert!(!html.contains("script"));
        assert!(clean("").is_err());
    }
    #[test]
    fn no_accountless_write() {
        let v = json!({"name":"Example","body_html":"<p>Text</p>"});
        assert!(check_args(v.as_object().expect("valid fixture")).is_err());
    }
}
