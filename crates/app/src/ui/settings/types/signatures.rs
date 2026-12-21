use crate::ui::undoable::UndoableText;

use rte::EditorState as RteEditorState;

/// A signature entry for display in the settings list.
/// Mirrors the relevant fields of `DbSignature` without depending on the db crate.
#[derive(Debug, Clone)]
pub struct SignatureEntry {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub body_html: String,
    pub body_text: Option<String>,
    pub is_default: bool,
    pub is_reply_default: bool,
}

impl SignatureEntry {
    pub fn revision(&self) -> ([u8; 32], String, bool, bool) {
        use sha2::Digest;
        (
            sha2::Sha256::digest(self.body_html.as_bytes()).into(),
            self.name.clone(),
            self.is_default,
            self.is_reply_default,
        )
    }
}

/// Request to save a signature, emitted upward to the App for DB persistence.
#[derive(Debug, Clone)]
pub struct SignatureSaveRequest {
    pub id: Option<String>,
    pub account_id: String,
    pub name: String,
    pub body_html: String,
    pub is_default: bool,
    pub is_reply_default: bool,
}

/// Editing state for the signature editor sheet.
#[derive(Debug, Clone)]
pub struct SignatureEditorState {
    /// The signature being edited (None = new).
    pub signature_id: Option<String>,
    pub account_id: String,
    pub name: UndoableText,
    /// Rich text editor state for the signature body.
    pub body_editor: RteEditorState,
    /// The color, font or size menu of the formatting toolbar that is open.
    pub format_bar: crate::ui::widgets::FormatBarState,
    /// Signature kept as HTML because the editor cannot hold it (images,
    /// tables), shown as a rendered preview instead of the editor.
    pub raw_html: Option<String>,
    pub preview: crate::ui::mail_body::HtmlBodyState,
    /// Why the last HTML import failed, shown under the preview.
    pub import_error: Option<String>,
    /// What Save found missing, shown next to the button until it is filled.
    pub save_error: Option<String>,
    pub is_default: bool,
    pub is_reply_default: bool,
    /// Whether fields have been modified since opening the editor.
    pub dirty: bool,
    pub body_changed: bool,
    pub original: Option<([u8; 32], String, bool, bool)>,
}

impl SignatureEditorState {
    pub fn blank() -> Self {
        Self {
            signature_id: None,
            account_id: String::new(),
            name: UndoableText::new(),
            body_editor: RteEditorState::new(),
            format_bar: crate::ui::widgets::FormatBarState::default(),
            raw_html: None,
            preview: crate::ui::mail_body::HtmlBodyState::compose_preview(),
            import_error: None,
            save_error: None,
            is_default: false,
            is_reply_default: false,
            dirty: false,
            body_changed: false,
            original: None,
        }
    }

    pub fn for_signature(sig: &SignatureEntry) -> Self {
        let mut editor = Self {
            signature_id: Some(sig.id.clone()),
            original: Some(sig.revision()),
            account_id: sig.account_id.clone(),
            name: UndoableText::with_initial(&sig.name),
            is_default: sig.is_default,
            is_reply_default: sig.is_reply_default,
            ..Self::blank()
        };
        editor.set_body(rte::mail_html::strip_route(&sig.body_html).to_owned());
        editor
    }

    /// Take `html` as the signature body: in the rich text editor when it
    /// can hold it, as HTML shown in the preview otherwise. Returns true
    /// when the preview is ready to render.
    pub fn set_body(&mut self, html: String) -> bool {
        // A signature copied out of a mail client carries the widths its
        // tables had on screen: with them a cell cannot grow as it is edited.
        let mut html = html;
        html = crate::signature_html::free_measured_table_widths(&html);
        if needs_raw_html(&html) {
            self.raw_html = Some(html);
            return self.preview.restart();
        }
        self.body_editor = RteEditorState::from_html(&html);
        self.raw_html = None;
        false
    }

    pub fn body_html(&self) -> String {
        self.raw_html
            .clone()
            .unwrap_or_else(|| self.body_editor.to_html())
    }
}

/// Whether editing this HTML in the rich text editor would lose part of it:
/// a style sheet, whose rules the editor does not carry.
fn needs_raw_html(html: &str) -> bool {
    html.to_ascii_lowercase().contains("<style")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor_for(body_html: &str) -> SignatureEditorState {
        SignatureEditorState::for_signature(&SignatureEntry {
            id: "signature-1".into(),
            account_id: "account-1".into(),
            name: "MonApp".into(),
            body_html: body_html.into(),
            body_text: None,
            is_default: false,
            is_reply_default: false,
        })
    }

    #[test]
    fn a_signature_with_an_image_on_its_own_line_opens_in_the_editor() {
        let editor = editor_for("<p>MonApp</p><img src=\"cid:logo\" width=\"120\" height=\"40\">");
        assert_eq!(editor.raw_html, None);
        assert!(matches!(
            editor.body_editor.document.block(1),
            Some(rte::Block::Image {
                width: Some(120),
                ..
            })
        ));
    }

    #[test]
    fn a_signature_with_a_linked_image_in_its_text_opens_in_the_editor_unchanged() {
        let body_html = "<p>MonApp <a href=\"https://example.com\">\
            <img src=\"cid:logo\" width=\"31\" height=\"31\"></a></p>";
        let editor = editor_for(body_html);
        assert_eq!(editor.raw_html, None);
        assert_eq!(editor.body_html(), body_html);
    }

    #[test]
    fn a_signature_laid_out_in_a_table_opens_in_the_editor_with_its_attributes() {
        let body_html = "<table cellpadding=\"0\" style=\"width:520px\"><tr>\
            <td style=\"padding:0cm 13.5pt 0cm 0.75pt;width:150pt\">\
            <p style=\"margin:0\">MonApp</p></td><td></td></tr></table>";
        let editor = editor_for(body_html);
        assert_eq!(editor.raw_html, None);
        assert!(matches!(
            editor.body_editor.document.block(0),
            Some(rte::Block::Table(_))
        ));
        assert_eq!(editor.body_html(), body_html);
    }

    #[test]
    fn a_signature_carrying_a_style_sheet_stays_as_html() {
        let body_html = "<style>p{margin:0}</style><p>MonApp</p>";
        let editor = editor_for(body_html);
        assert_eq!(editor.raw_html.as_deref(), Some(body_html));
        assert_eq!(editor.body_html(), body_html);
    }
}

#[derive(Debug, Clone)]
pub enum SignatureCommand {
    Link,
    LinkText(String),
    LinkUrl(String),
    InsertLink,
    Choose,
    Account(String),
    Default {
        account: String,
        reply: bool,
        id: String,
    },
    Duplicate,
    Import,
    Source,
    SourceEdit(iced::widget::text_editor::Action),
    Mobile(bool),
    Copy,
    Try,
    More,
    Cancel,
    Discard,
    SaveAndContinue,
}

#[derive(Debug, Clone)]
pub struct SignatureDetail {
    pub folder: String,
    pub thumbnail: Option<iced::widget::image::Handle>,
}

#[derive(Default, Debug)]
pub struct SignaturePage {
    pub account: String,
    pub selected: Option<String>,
    pub details: std::collections::BTreeMap<String, SignatureDetail>,
    pub request: Option<uuid::Uuid>,
    pub choosing: bool,
    pub mobile: bool,
    pub more: bool,
    pub link: Option<(String, String)>,
    pub saving: bool,
    pub waiting: bool,
    pub notice: Option<String>,
    pub source: Option<iced::widget::text_editor::Content>,
    pub deferred: Option<Box<super::SettingsMessage>>,
    pub after_save: Option<Box<super::SettingsMessage>>,
}

impl super::Settings {
    pub fn signature_account(&self) -> Option<&super::ManagedAccount> {
        self.managed_accounts
            .iter()
            .find(|a| a.id == self.signature_page.account)
            .or_else(|| self.managed_accounts.first())
    }
    pub fn signature_dirty(&self) -> bool {
        self.signature_editor.as_ref().is_some_and(|e| e.dirty)
    }
    pub fn refresh_signature_selection(&mut self) {
        if self.active_tab != super::Tab::Signatures
            || self.signature_dirty()
            || self.signature_page.saving
            || self.signature_page.waiting
        {
            return;
        }
        let Some(account) = self.signature_account().map(|a| a.id.clone()) else {
            self.signature_editor = None;
            return;
        };
        let selected = self
            .signatures
            .iter()
            .filter(|s| s.account_id == account)
            .max_by_key(|s| {
                (
                    Some(&s.id) == self.signature_page.selected.as_ref(),
                    s.is_default,
                    s.is_reply_default,
                )
            });
        self.signature_page.account = account;
        self.signature_page.selected = selected.map(|s| s.id.clone());
        self.signature_editor = selected.map(SignatureEditorState::for_signature);
        self.signature_page.source = None;
        self.signature_page.more = false;
        self.signature_page.link = None;
        self.confirm_delete_signature = None;
        self.open_select = None;
    }
    pub fn signature_output(&self) -> Option<String> {
        let editor = self.signature_editor.as_ref()?;
        if let Some(code) = &self.signature_page.source {
            return Some(code.text());
        }
        if !editor.body_changed
            && let Some(original) = self.signatures.iter().find(|s| {
                Some(&s.id) == editor.signature_id.as_ref() && s.account_id == editor.account_id
            })
        {
            return Some(rte::mail_html::strip_route(&original.body_html).to_owned());
        }
        Some(editor.body_html())
    }
}
