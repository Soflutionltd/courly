//! Templates: reusable messages stored on this computer. A click drops one
//! into the message being written, or starts a new message with it.

use iced::widget::{Space, button, column, container, row, text, text_input};
use iced::{Alignment, Element, Length};
use rte::{Action as RteAction, BlockKind, EditAction, InlineStyle, rich_text_editor};
use rust_i18n::t;

use crate::icon;
use crate::ui::layout::*;
use crate::ui::theme;
use crate::ui::widgets;

/// Characters of body text shown under a template's name.
const PREVIEW_CHARS: usize = 120;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    pub id: String,
    pub account_id: Option<String>,
    pub name: String,
    pub subject: Option<String>,
    pub body_html: String,
    preview: String,
    thumbnail: Option<iced::widget::image::Handle>,
}

// Decode only the first small embedded raster, once at load. Never contact
// an image host, follow a file URL or open an attachment for the sidebar.
fn thumbnail(html: &str) -> Option<iced::widget::image::Handle> {
    const MAX_SOURCE_BYTES: usize = 512 * 1024;
    const MAX_PIXELS: u64 = 2_000_000;
    const WIDTH: u32 = 104;
    const HEIGHT: u32 = 52;
    if html.len() > MAX_SOURCE_BYTES || !html.contains("data:image/") {
        return None;
    }
    let img = rte::mail_html::extract_data_images(html, "preview")
        .1
        .into_iter()
        .next()?;
    let (width, height) = image::ImageReader::new(std::io::Cursor::new(&img.data))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return None;
    }
    let pixels = image::load_from_memory(&img.data)
        .ok()?
        .thumbnail(WIDTH, HEIGHT)
        .to_rgba8();
    Some(iced::widget::image::Handle::from_rgba(
        pixels.width(),
        pixels.height(),
        pixels.into_raw(),
    ))
}

impl Template {
    pub fn visible_for(&self, active: Option<&str>) -> bool {
        self.account_id.is_none() || self.account_id.as_deref() == active
    }

    pub fn version(&self) -> String {
        rtsk::db::queries_extra::template_version(
            self.account_id.as_deref(),
            &self.name,
            self.subject.as_deref(),
            &self.body_html,
        )
    }

    pub fn new(
        id: String,
        account_id: Option<String>,
        name: String,
        subject: Option<String>,
        body_html: String,
    ) -> Self {
        let document = rte::html_parse::from_html(&body_html);
        let text: Vec<String> = document
            .blocks
            .iter()
            .map(|block| block.flattened_text())
            .filter(|line| !line.trim().is_empty())
            .collect();
        let preview = text.join(" ").chars().take(PREVIEW_CHARS).collect();
        Self {
            id,
            account_id,
            name,
            subject,
            thumbnail: thumbnail(&body_html),
            body_html,
            preview,
        }
    }

    fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || self.name.to_lowercase().contains(&query)
            || self
                .subject
                .as_deref()
                .is_some_and(|subject| subject.to_lowercase().contains(&query))
            || self.preview.to_lowercase().contains(&query)
    }
}

/// The template being written or changed.
pub struct Editor {
    pub version: Option<String>,
    pub id: Option<String>,
    pub account_id: Option<String>,
    pub scope_open: bool,
    pub name: String,
    pub subject: String,
    pub body: rte::EditorState,
    /// The color, font or size menu of the formatting bar that is open.
    pub format_bar: widgets::FormatBarState,
    pub saving: bool,
}

impl Editor {
    fn can_save(&self) -> bool {
        !self.saving && !self.name.trim().is_empty()
    }
}

#[derive(Default)]
pub struct Templates {
    pub templates: Vec<Template>,
    pub query: String,
    pub editor: Option<Editor>,
    pub confirm_delete: Option<String>,
}

impl Templates {
    pub fn find(&self, id: &str) -> Option<&Template> {
        self.templates.iter().find(|template| template.id == id)
    }

    pub fn start_new(&mut self, default_account_id: Option<String>) {
        self.confirm_delete = None;
        self.editor = Some(Editor {
            version: None,
            id: None,
            account_id: default_account_id,
            scope_open: false,
            name: String::new(),
            subject: String::new(),
            body: rte::EditorState::new(),
            format_bar: widgets::FormatBarState::default(),
            saving: false,
        });
    }

    pub fn start_edit(&mut self, id: &str) {
        let Some(template) = self.find(id) else {
            return;
        };
        let editor = Editor {
            version: Some(template.version()),
            id: Some(template.id.clone()),
            account_id: template.account_id.clone(),
            scope_open: false,
            name: template.name.clone(),
            subject: template.subject.clone().unwrap_or_default(),
            body: rte::EditorState::from_html(&template.body_html),
            format_bar: widgets::FormatBarState::default(),
            saving: false,
        };
        self.confirm_delete = None;
        self.editor = Some(editor);
    }
}

#[derive(Debug, Clone)]
pub enum TemplatesMessage {
    Loaded(Result<Vec<Template>, String>),
    Query(String),
    Favorite(String),
    Studio(crate::studio::Event),
    New,
    Edit(String),
    Name(String),
    ToggleScopeMenu,
    AccountScope(Option<String>),
    Subject(String),
    Body(RteAction),
    /// Open the color, font or size menu, or close it if it is the open one.
    ToggleFormatMenu(widgets::FormatMenu),
    /// Text typed in the open formatting menu's field.
    FormatQuery(String),
    /// Pick font files to install, from the bottom of the font list.
    InstallFonts,
    /// Open the system's font manager, from the bottom of the font list.
    OpenFontManager,
    Save,
    Saved(Result<String, String>),
    Cancel,
    Delete(String),
    ConfirmDelete(String),
    CancelDelete,
    Deleted(Result<(), String>),
    Insert(String),
}

pub fn view<'a>(
    state: &'a Templates,
    accounts: &[(&'a str, &'a str)],
    registry: &'a super::extensions::Registry,
    active: Option<&str>,
) -> Element<'a, TemplatesMessage> {
    let content = match &state.editor {
        Some(editor) => editor_view(editor, accounts),
        None => list_view(active, state, registry, accounts),
    };
    container(content).padding(PAD_SIDE_PANEL).into()
}

fn scope_label<'a>(
    account_id: Option<&str>,
    accounts: &[(&'a str, &'a str)],
) -> std::borrow::Cow<'a, str> {
    match account_id {
        Some(id) => accounts
            .iter()
            .find(|(acc_id, _)| *acc_id == id)
            .map(|(_, name)| std::borrow::Cow::Borrowed(*name))
            .unwrap_or_else(|| t!("main.side_panel.templates.scope_personal")),
        None => t!("main.side_panel.templates.scope_personal"),
    }
}

fn list_view<'a>(
    active: Option<&str>,
    state: &'a Templates,
    registry: &'a super::extensions::Registry,
    accounts: &[(&'a str, &'a str)],
) -> Element<'a, TemplatesMessage> {
    let search = text_input(t!("main.side_panel.templates.search"), &state.query)
        .on_input(TemplatesMessage::Query)
        .padding(PAD_INPUT)
        .size(TEXT_MD)
        .style(theme::TextInputClass::TitleSearch.style());
    let header = row![
        icon::search().size(ICON_XL).style(text::secondary),
        search,
        widgets::nav_icon_button(icon::plus(), false, TemplatesMessage::New),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);

    let manage = button(
        row![
            icon::settings().size(ICON_XL),
            Space::new().width(SPACE_XS),
            text(t!("azur.tpl_settings"))
                .size(TEXT_LG)
                .style(theme::TextClass::Accent.style())
        ]
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .style(theme::ButtonClass::Action.style())
    .on_press(TemplatesMessage::Studio(crate::studio::Event::Library));
    let mut list = column![header].spacing(SPACE_SM);
    if !state.templates.iter().any(|m| m.visible_for(active)) {
        return list
            .push(manage)
            .push(hint(t!("main.side_panel.templates.empty")))
            .push(
                button(text(t!("main.side_panel.templates.new")).size(TEXT_SM))
                    .on_press(TemplatesMessage::New)
                    .padding(PAD_BUTTON)
                    .style(theme::ButtonClass::Primary.style()),
            )
            .into();
    }
    list = list.push(
        text(t!("azur.mine").to_uppercase())
            .size(TEXT_SM)
            .font(crate::font::text_semibold())
            .style(text::secondary),
    );

    let mut shown = 0_usize;
    let mut sorted: Vec<_> = state
        .templates
        .iter()
        .filter(|template| template.visible_for(active) && template.matches(&state.query))
        .collect();
    sorted.sort_by_key(|m| {
        (
            !registry.favorites.contains(&m.id),
            registry
                .recent
                .iter()
                .position(|v| v == &m.id)
                .unwrap_or(usize::MAX),
        )
    });
    for template in sorted {
        shown += 1;
        list = list.push(
            if state.confirm_delete.as_deref() == Some(template.id.as_str()) {
                confirm_row(template)
            } else {
                template_row(
                    template,
                    accounts,
                    registry.favorites.contains(&template.id),
                )
            },
        );
    }
    if shown == 0 {
        list = list.push(hint(t!(
            "main.side_panel.templates.no_match",
            query = state.query.trim()
        )));
    }
    list.push(manage).into()
}

fn hint<'a>(message: std::borrow::Cow<'a, str>) -> Element<'a, TemplatesMessage> {
    text(message)
        .size(TEXT_SM)
        .style(theme::TextClass::Tertiary.style())
        .into()
}

fn template_row<'a>(
    template: &'a Template,
    accounts: &[(&'a str, &'a str)],
    favorite: bool,
) -> Element<'a, TemplatesMessage> {
    let detail = template
        .subject
        .as_deref()
        .filter(|subject| !subject.is_empty())
        .unwrap_or(&template.preview);
    let scope = scope_label(template.account_id.as_deref(), accounts);
    let subtitle = if detail.is_empty() {
        scope.into_owned()
    } else {
        format!("{scope} · {detail}")
    };
    let summary = column![
        text(&template.name)
            .size(TEXT_MD)
            .font(crate::font::text_semibold())
            .wrapping(text::Wrapping::None),
        text(subtitle)
            .size(TEXT_SM)
            .style(theme::TextClass::Tertiary.style())
            .wrapping(text::Wrapping::None),
    ]
    .spacing(SPACE_XXXS);
    let preview: Element<'_, TemplatesMessage> = match &template.thumbnail {
        Some(handle) => iced::widget::image(handle.clone())
            .width(SPACE_XXL)
            .height(SPACE_LG)
            .into(),
        None => theme::azur::templates(AVATAR_THREAD_CARD),
    };
    let insert = button(
        container(
            row![preview, summary]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .clip(true),
    )
    .on_press(TemplatesMessage::Insert(template.id.clone()))
    .padding(PAD_NAV_ITEM)
    .style(theme::ButtonClass::Action.style())
    .width(Length::Fill);
    column![
        insert,
        row![
            button(text(t!("azur.insert")).size(TEXT_SM))
                .style(theme::ButtonClass::Action.style())
                .on_press(TemplatesMessage::Insert(template.id.clone())),
            Space::new().width(Length::Fill),
            widgets::nav_icon_button(
                icon::star(),
                favorite,
                TemplatesMessage::Favorite(template.id.clone())
            ),
            widgets::nav_icon_button(
                icon::pencil(),
                false,
                TemplatesMessage::Edit(template.id.clone())
            ),
            widgets::nav_icon_button(
                icon::trash(),
                false,
                TemplatesMessage::Delete(template.id.clone())
            )
        ]
        .align_y(Alignment::Center),
        widgets::divider()
    ]
    .into()
}

fn confirm_row(template: &Template) -> Element<'_, TemplatesMessage> {
    let question = text(t!(
        "main.side_panel.templates.delete_confirm",
        name = template.name.as_str()
    ))
    .size(TEXT_SM)
    .style(text::danger);
    let actions = row![
        Space::new().width(Length::Fill),
        text_button(
            t!("main.side_panel.templates.cancel"),
            TemplatesMessage::CancelDelete
        ),
        button(text(t!("main.side_panel.templates.delete")).size(TEXT_SM))
            .on_press(TemplatesMessage::ConfirmDelete(template.id.clone()))
            .padding(PAD_BUTTON)
            .style(theme::ButtonClass::Destructive.style()),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);
    container(column![question, actions].spacing(SPACE_XS))
        .padding(PAD_NAV_ITEM)
        .style(theme::ContainerClass::Elevated.style())
        .into()
}

fn text_button<'a>(
    label: std::borrow::Cow<'a, str>,
    on_press: TemplatesMessage,
) -> Element<'a, TemplatesMessage> {
    button(text(label).size(TEXT_SM).style(text::base))
        .on_press(on_press)
        .padding(PAD_BUTTON)
        .style(theme::ButtonClass::Secondary.style())
        .into()
}

fn editor_view<'a>(
    editor: &'a Editor,
    accounts: &[(&'a str, &'a str)],
) -> Element<'a, TemplatesMessage> {
    let title = if editor.id.is_some() {
        t!("main.side_panel.templates.edit_title")
    } else {
        t!("main.side_panel.templates.new_title")
    };
    let name = text_input(
        t!("main.side_panel.templates.name_placeholder"),
        &editor.name,
    )
    .on_input(TemplatesMessage::Name)
    .padding(PAD_INPUT)
    .size(TEXT_SM);
    let personal_label: &'static str = match t!("main.side_panel.templates.scope_personal_long") {
        std::borrow::Cow::Borrowed(s) => s,
        std::borrow::Cow::Owned(s) => s.leak(),
    };
    let mut scope_options = Vec::with_capacity(accounts.len() + 1);
    scope_options.push(widgets::SelectOption {
        value: String::new(),
        label: personal_label,
        icon: None,
    });
    for (acc_id, acc_name) in accounts {
        scope_options.push(widgets::SelectOption {
            value: (*acc_id).to_owned(),
            label: acc_name,
            icon: None,
        });
    }
    let selected_scope = editor.account_id.as_deref().unwrap_or("");
    let scope_picker = widgets::select_with_icons(
        scope_options,
        Some(selected_scope),
        editor.scope_open,
        true,
        personal_label,
        TemplatesMessage::ToggleScopeMenu,
        |value| TemplatesMessage::AccountScope((!value.is_empty()).then_some(value)),
    );
    let scope_section = column![
        scope_picker,
        text(t!("main.side_panel.templates.scope_hint"))
            .size(TEXT_XS)
            .style(theme::TextClass::Tertiary.style()),
    ]
    .spacing(SPACE_XXS);
    let subject = text_input(
        t!("main.side_panel.templates.subject_placeholder"),
        &editor.subject,
    )
    .on_input(TemplatesMessage::Subject)
    .padding(PAD_INPUT)
    .size(TEXT_SM);
    let body = container(
        rich_text_editor(&editor.body)
            .on_action(TemplatesMessage::Body)
            .font(crate::ui::widgets::mail_font())
            .height(Length::Fixed(TEMPLATE_EDITOR_HEIGHT))
            .width(Length::Fill),
    )
    .padding(PAD_NAV_ITEM)
    .style(theme::ContainerClass::EditorField.style());

    let mut save = button(text(t!("main.side_panel.templates.save")).size(TEXT_SM))
        .padding(PAD_BUTTON)
        .style(theme::ButtonClass::Primary.style());
    if editor.can_save() {
        save = save.on_press(TemplatesMessage::Save);
    }
    let actions = row![
        Space::new().width(Length::Fill),
        text_button(
            t!("main.side_panel.templates.cancel"),
            TemplatesMessage::Cancel
        ),
        save,
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);

    column![
        text(title).size(TEXT_XL).font(crate::font::text_semibold()),
        field(t!("main.side_panel.templates.name"), name.into()),
        field(t!("main.side_panel.templates.scope"), scope_section.into()),
        field(t!("main.side_panel.templates.subject"), subject.into()),
        field(
            t!("main.side_panel.templates.body"),
            column![formatting_bar(editor, true), body]
                .spacing(SPACE_XXS)
                .into()
        ),
        actions,
    ]
    .spacing(SPACE_SM)
    .into()
}

fn field<'a>(
    label: std::borrow::Cow<'a, str>,
    input: Element<'a, TemplatesMessage>,
) -> Element<'a, TemplatesMessage> {
    column![
        text(label)
            .size(TEXT_SM)
            .style(theme::TextClass::Tertiary.style()),
        input,
    ]
    .spacing(SPACE_XXS)
    .into()
}

pub(crate) fn formatting_bar<'a>(
    editor: &'a Editor,
    allow_tables: bool,
) -> Element<'a, TemplatesMessage> {
    let edit = |action| TemplatesMessage::Body(RteAction::Edit(action));
    let caret = widgets::CaretContext::of(&editor.body);
    let style_tool = |glyph: fn() -> iced::widget::Text<'a>, label, style: InlineStyle| {
        widgets::Tool::toggle(
            glyph,
            label,
            edit(EditAction::ToggleInlineStyle(style)),
            caret.style.contains(style),
        )
    };
    let list_tool = |glyph: fn() -> iced::widget::Text<'a>, label, ordered| {
        widgets::Tool::icon(
            glyph,
            label,
            edit(EditAction::SetBlockType(BlockKind::ListItem { ordered })),
        )
    };
    let bar = widgets::format_bar(
        &editor.format_bar,
        caret,
        TemplatesMessage::ToggleFormatMenu,
        TemplatesMessage::FormatQuery,
        edit,
        Some(widgets::FontInstall {
            from_file: TemplatesMessage::InstallFonts,
            open_manager: TemplatesMessage::OpenFontManager,
        }),
    );
    // The side panel is narrow: the last tools fold into the "more" panel
    // so the bar holds on one line.
    let mut tools = vec![
        bar.font,
        bar.size,
        style_tool(icon::bold, t!("compose.format.bold"), InlineStyle::BOLD),
        style_tool(
            icon::italic,
            t!("compose.format.italic"),
            InlineStyle::ITALIC,
        ),
        style_tool(
            icon::underline,
            t!("compose.format.underline"),
            InlineStyle::UNDERLINE,
        ),
        bar.color,
        bar.highlight,
        list_tool(icon::list, t!("compose.format.bulleted_list"), false),
        list_tool(icon::list_ordered, t!("compose.format.numbered_list"), true),
        bar.alignment,
        bar.block,
        style_tool(
            icon::strikethrough,
            t!("compose.format.strikethrough"),
            InlineStyle::STRIKETHROUGH,
        ),
        bar.line_height,
        bar.outdent,
        bar.indent,
        bar.smaller,
        bar.larger,
    ];
    if allow_tables {
        tools.push(bar.table);
    }
    tools.push(bar.clear);
    widgets::toolbar(
        tools,
        &editor.format_bar,
        TemplatesMessage::ToggleFormatMenu,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template(name: &str, subject: Option<&str>, body: &str) -> Template {
        Template::new(
            "id".to_string(),
            None,
            name.to_string(),
            subject.map(str::to_string),
            body.to_string(),
        )
    }

    #[test]
    fn previews_ignore_remote_and_invalid_images() {
        assert!(super::thumbnail("<img src='https://example.invalid/test.png'>").is_none());
        assert!(super::thumbnail(r#"<img src="data:image/png;base64,AAAA">"#).is_none());
    }
    #[test]
    fn preview_joins_the_body_lines() {
        let reply = template("Relance", None, "<p>Bonjour,</p><p></p><p>Merci</p>");
        assert_eq!(reply.preview, "Bonjour, Merci");
    }

    #[test]
    fn search_looks_at_name_subject_and_text_ignoring_case() {
        let quote = template("Devis", Some("Votre devis"), "<p>Ci-joint le tarif</p>");
        assert!(quote.matches(""));
        assert!(quote.matches("dev"));
        assert!(quote.matches("VOTRE"));
        assert!(quote.matches("tarif"));
        assert!(!quote.matches("facture"));
    }

    #[test]
    fn team_templates_follow_the_active_mailbox() {
        let mut m = template("Welcome", None, "Hi");
        assert!(m.visible_for(None));
        m.account_id = Some("reservations".into());
        assert!(m.visible_for(Some("reservations")));
        assert!(!m.visible_for(Some("bar")));
        assert!(!m.visible_for(None));
    }

    #[test]
    fn editing_starts_from_the_stored_template() {
        let mut state = Templates {
            templates: vec![template("Devis", Some("Votre devis"), "<p>Bonjour</p>")],
            ..Templates::default()
        };
        state.start_edit("id");
        let editor = state.editor.as_ref().expect("editor open");
        assert_eq!(editor.id.as_deref(), Some("id"));
        assert_eq!(editor.subject, "Votre devis");
        assert!(editor.body.to_html().contains("Bonjour"));
        assert!(editor.can_save());
    }
}
