//! Email template wire types: `template.save` creates or updates one
//! template, `template.delete` removes one. `account_id: Some(id)` scopes
//! the template to that mailbox so every client attached to it shares it;
//! `None` marks a personal cross-account template.

use serde::{Deserialize, Serialize};

/// `template.save` request body. `id` set updates that template, unset
/// creates one. An empty or blank `subject` is stored as no subject.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateSaveParams {
    /// Content fingerprint when the editor opened. Older clients omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    pub body_html: String,
}

/// `template.save` ack: the id of the stored template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateSaveAck {
    pub id: String,
}

/// `template.delete` request body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateDeleteParams {
    pub id: String,
}

/// `template.delete` ack. Deleting a missing template is not an error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateDeleteAck;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_params_omit_absent_id_and_subject() {
        let params = TemplateSaveParams {
            expected_version: None,
            id: None,
            account_id: None,
            name: "Relance".to_string(),
            subject: None,
            body_html: "<p>Bonjour,</p>".to_string(),
        };
        let json = serde_json::to_value(&params).expect("serialize");
        let object = json.as_object().expect("object");
        assert!(!object.contains_key("id"));
        assert!(!object.contains_key("account_id"));
        assert!(!object.contains_key("subject"));
        let recovered: TemplateSaveParams = serde_json::from_value(json).expect("deserialize");
        assert_eq!(params, recovered);
    }
}
