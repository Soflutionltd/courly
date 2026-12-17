//! Render the real workspace without a mailbox or a visible window.
use super::*;
use iced::{Element, Size, window};
struct Preview {
    id: window::Id,
    editor: Editor,
    step: usize,
}
#[derive(Clone, Debug)]
enum Tick {
    Ready,
    Capture,
    Editor(Box<Action>),
    Frame(window::Screenshot),
    Timeout,
}
pub fn run_signature_preview() -> iced::Result {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--team-templates")
    {
        preview_team_templates();
        return Ok(());
    }
    rust_i18n::set_locale("fr");
    preview_collection();
    let boot = || {
        let account = Account {
            id: "demo".into(),
            email: "clara@example.com".into(),
            name: "Clara Marin".into(),
        };
        let mut draft = Draft::new(&account);
        let doc = &mut draft.design;
        doc.put("title", "Architecte");
        doc.put("company", "ATELIER RIVE");
        doc.put("address", "12 rue des Jardins");
        doc.put("site", "https://example.com");
        doc.put("phone", "01 99 00 12 34");
        doc.put("button", "Prendre rendez-vous");
        doc.put("url", "https://example.com/contact");
        doc.put("folder", "Studio");
        doc.put(
            "eco",
            "Pensons à l’environnement. N’imprimez ce message que si nécessaire.",
        );
        doc.put("banner_url", "https://example.com/projects");
        doc.put("whatsapp", "https://example.com/chat");
        doc.put("instagram", "https://example.com/photos");
        let fixture: Value = serde_json::from_str(
            &std::fs::read_to_string("extensions/templates/studio.json").expect("preview art"),
        )
        .expect("studio");
        doc.put("banner", {
            use base64::Engine as _;
            let (_, bytes) = fixture["assets"][0]
                .as_str()
                .expect("banner")
                .split_once(',')
                .expect("test image prefix");
            let image = image::load_from_memory(
                &base64::engine::general_purpose::STANDARD
                    .decode(bytes)
                    .expect("test image bytes"),
            )
            .expect("decode test artwork");
            document::png(&image.thumbnail(980, 360)).expect("encode banner")
        });
        // An optional local design fixture provides only the three test media.
        // Every control, line of text, contact and link is rendered by the editor.
        if let Some(path) = std::env::args_os().nth(1) {
            let fixture = image::open(path).expect("signature media fixture");
            assert_eq!((fixture.width(), fixture.height()), (1568, 1003));
            for (key, left, top, width, height) in [
                ("photo", 375, 466, 176, 176),
                ("logo", 964, 481, 124, 65),
                ("banner", 354, 672, 792, 155),
            ] {
                doc.put(
                    key,
                    document::png(&fixture.crop_imm(left, top, width, height))
                        .expect("fixture asset"),
                );
            }
            doc.put("linkedin", "https://example.com/profile");
            doc.put("title", "ARCHITECTE");
            for (name, size) in [
                ("width", 740),
                ("photo_size", 162),
                ("name_size", 38),
                ("logo_size", 112),
                ("size", 17),
                ("gap", 22),
            ] {
                doc.sizes.insert(name.into(), size);
            }
        }
        let mut editor = Editor::new(vec![account.clone()], draft);
        for layout in ["compact", "personal"] {
            let mut item = Draft::new(&account);
            item.id = Some(layout.into());
            item.name = view::title(layout).into();
            item.design.preset(layout);
            item.design.put("title", "Architecte");
            if layout == "compact" {
                item.design.put("photo", editor.draft.design.get("photo"));
            }
            editor.list.push(item);
        }
        let (id, task) = window::open(window::Settings {
            visible: false,
            size: Size::new(1568., 1004.),
            ..Default::default()
        });
        (
            Preview {
                id,
                editor,
                step: 0,
            },
            Task::batch([
                task.map(|_| Tick::Ready),
                Task::perform(
                    async { tokio::time::sleep(std::time::Duration::from_secs(70)).await },
                    |_| Tick::Timeout,
                ),
            ]),
        )
    };
    let mut app = iced::daemon(boot, update, view)
        .theme(|_: &Preview, _| crate::ui::theme::light_theme())
        .default_font(crate::font::text());
    for font in crate::font::load() {
        app = app.font(font);
    }
    app.run()
}
fn editor_tick(message: Message) -> Tick {
    let Message::SidePanel(crate::ui::side_panel::SidePanelMessage::Studio(Event::Signatures(
        action,
    ))) = message
    else {
        panic!("Unexpected preview message");
    };
    Tick::Editor(action)
}
fn update(state: &mut Preview, event: Tick) -> Task<Tick> {
    let id = state.id;
    match event {
        Tick::Editor(action) => {
            let task = state.editor.change(*action).map(editor_tick);
            if state.editor.loading_gallery {
                return task;
            }
            assert_eq!(state.editor.gallery.len(), catalog::COLLECTION.len());
            task.chain(Task::done(Tick::Capture))
        }
        Tick::Ready => {
            let editor = &mut state.editor;
            let (width, zoom) = editor.dimensions();
            let html = editor
                .draft
                .design
                .clone()
                .preview_field(editor.dark, editor.mobile, editor.editing)
                .expect("signature");
            let page = surface::paint_document(&html, width, zoom, true);
            assert!(
                page.areas
                    .iter()
                    .any(|(index, area)| *index == 0 && area.width > 20.)
            );
            assert!(
                page.areas
                    .iter()
                    .any(
                        |(index, area)| document::TARGETS.get(*index) == Some(&"address")
                            && area.width > 0.
                    )
            );
            editor.preview = Some(Arc::new(page));
            Task::perform(
                async { tokio::time::sleep(std::time::Duration::from_millis(450)).await },
                |()| (),
            )
            .then(move |()| window::screenshot(id))
            .map(|_| Tick::Capture)
        }
        Tick::Capture => Task::perform(
            async { tokio::time::sleep(std::time::Duration::from_millis(450)).await },
            |()| (),
        )
        .then(move |()| window::screenshot(id))
        .map(Tick::Frame),
        Tick::Timeout => panic!("Signature preview timeout"),
        Tick::Frame(frame) => {
            let pixels = image::RgbaImage::from_raw(
                frame.size.width,
                frame.size.height,
                frame.rgba.to_vec(),
            )
            .expect("pixels");
            let pixels = image::DynamicImage::ImageRgba8(pixels).thumbnail(1568, 1004);
            let folder = std::path::Path::new("target/signature-iced-check");
            std::fs::create_dir_all(folder).expect("capture folder");
            pixels
                .save(folder.join(format!(
                    "{}.png",
                    [
                        "editor",
                        "resize",
                        "style",
                        "rules",
                        "mobile",
                        "close",
                        "social",
                        "html",
                        "gallery",
                        "template",
                        "inline",
                        "selected",
                        "typed",
                        "cleared",
                        "logo",
                        "logo-zoom"
                    ][state.step]
                )))
                .expect("capture");
            let editor = &mut state.editor;
            match state.step {
                0 => {
                    let _task = editor.change(Action::Opening(text_editor::Action::SelectAll));
                    let _task = editor.change(Action::Opening(text_editor::Action::Edit(
                        text_editor::Edit::Paste(Arc::new(
                            "Bonjour,\nMerci pour votre retour.\nÀ bientôt,".into(),
                        )),
                    )));
                    editor.section = "banner";
                }
                1 => {
                    editor.section = "identity";
                    editor.tab = 1;
                }
                2 => editor.tab = 2,
                3 => {
                    editor.mobile = true;
                    editor.dark = true;
                    editor.tab = 0;
                }
                4 => {
                    editor.pending = Some(Next::Close);
                }
                5 => {
                    editor.pending = None;
                    editor.mobile = false;
                    editor.dark = false;
                    editor.section = "social";
                }
                6 => {
                    editor.section = "source";
                    let code = "<p><strong>Atelier</strong></p>";
                    editor.draft.design.put("source", code);
                    editor.html = text_editor::Content::with_text(code);
                }
                7 => {
                    state.step += 1;
                    return editor.change(Action::Tab(3)).map(editor_tick);
                }
                8 => {
                    let _task = editor.change(Action::Template(0));
                }
                9 => {
                    let _task = editor.change(Action::Inline(
                        "name",
                        text_editor::Action::Click(
                            iced::Point::new(1., 10.),
                            iced::advanced::mouse::click::Kind::Single,
                        ),
                    ));
                }
                10 => {
                    let _task =
                        editor.change(Action::Inline("name", text_editor::Action::SelectAll));
                }
                11 => {
                    let _task = editor.change(Action::Inline(
                        "name",
                        text_editor::Action::Edit(text_editor::Edit::Paste(Arc::new(
                            "Éléonore Rivière".into(),
                        ))),
                    ));
                }
                12 => {
                    let _task =
                        editor.change(Action::Inline("name", text_editor::Action::SelectAll));
                    let _task = editor.change(Action::Inline(
                        "name",
                        text_editor::Action::Edit(text_editor::Edit::Backspace),
                    ));
                }
                13 | 14 => {
                    let zoomed = state.step == 14;
                    let graphic = editor
                        .draft
                        .design
                        .get(if zoomed { "logo" } else { "banner" })
                        .to_owned();
                    let mut draft = Draft {
                        account: "demo".into(),
                        name: "Logo".into(),
                        ..Draft::default()
                    };
                    if zoomed {
                        editor.zoom = 16;
                        draft.design.sizes.insert("width".into(), 740);
                        draft.design.put("align", "right");
                        draft.design.put("opening", "Test\n".repeat(29));
                    } else {
                        draft.design.put("opening", "===\n==");
                    }
                    editor.replace(draft);
                    let asset = editor.media_target("logo").prepare(graphic).expect("logo");
                    state.step += 1;
                    return editor
                        .change(Action::File(editor.session, Ok(Some(asset))))
                        .map(editor_tick)
                        .chain(Task::done(Tick::Capture));
                }
                _ => return window::close(id).chain(iced::exit()),
            }
            state.step += 1;
            if state.step == 10 {
                return iced::widget::operation::focus("signature-field")
                    .chain(Task::done(Tick::Ready));
            }
            Task::done(Tick::Ready)
        }
    }
}
fn view(state: &Preview, _: window::Id) -> Element<'_, Tick> {
    use crate::ui::{chrome, search_scope};
    let scope = search_scope::scope_button(
        &search_scope::SearchScopeState::default(),
        &search_scope::SearchScopeChoice::AllMailboxes,
        &[],
        true,
    );
    let search = search_scope::field(
        scope,
        None,
        iced::widget::text_input("Rechercher", "")
            .size(crate::ui::layout::TEXT_MD)
            .padding(crate::ui::layout::PAD_INPUT)
            .style(crate::ui::theme::TextInputClass::TitleSearch.style())
            .on_input(|_| Message::SearchClear)
            .into(),
        false,
    );
    let bar = chrome::workspace_bar(
        crate::app::AppMode::Mail,
        false,
        ("", Default::default()),
        Some((true, "Signatures")),
        search,
        Some("Demo"),
        None,
    )
    .map(|_| Tick::Ready);
    iced::widget::column![bar, state.editor.view(1568.).map(|_| Tick::Ready)].into()
}

/// Render the examples with the mail renderer and a fictional mailbox.
fn preview_team_templates() {
    let mut board = String::from(
        r#"<body style="margin:0;padding:36px 48px;background:#ffffff;color:#17233a;font:14px Arial"><div style="font-size:23px;font-weight:bold">Courly &nbsp; / &nbsp; Signatures</div>"#,
    );
    for name in ["Horizon", "Folio", "Linea"] {
        let path = format!("crates/app/examples/signature-templates/{name}.courlyteam");
        let design: Design =
            serde_json::from_slice(&std::fs::read(path).expect("team example")).expect("design");
        let mut sample = design.team().expect("team export");
        sample.put("name", "Taylor Hill");
        sample.put("email", "taylor@example.com");
        if name != "Linea" {
            sample.put("title", "Creative Director");
            sample.put("site", "https://example.com");
        }
        board.push_str(&format!(r#"<div style="margin:30px 0 10px;padding-top:16px;border-top:1px solid #dfe4ea;font-size:12px;letter-spacing:2px;color:#516180">{}</div>"#,name.to_uppercase()));
        board.push_str(&sample.render(false, false).expect("signature"));
    }
    board.push_str("</body>");
    render_sheet(board, 640., "target/team-templates.png");
}

fn preview_collection() {
    let mut board = String::from(
        r#"<body style="margin:0;padding:24px 36px 48px;background:#ffffff;color:#17233a;font:14px Arial"><div style="font-size:29px;font-weight:bold;padding:16px 16px 30px">Courly &nbsp; / &nbsp; Signatures</div><table role="presentation" width="100%" cellpadding="0" cellspacing="0">"#,
    );
    for row in catalog::COLLECTION.chunks(3) {
        board.push_str("<tr>");
        for template in row {
            let html = template.sample().render(false, false).expect("sample");
            board.push_str(&format!(r#"<td width="33%" valign="top" style="vertical-align:top;padding:0 16px 35px"><div style="border-top:1px solid #DCE1E8;padding:15px 0;font-weight:bold;letter-spacing:1px;color:#516180">{}</div>{html}</td>"#, template.name.to_uppercase()));
        }
        board.push_str("</tr>");
    }
    board.push_str("</table></body>");
    render_sheet(board, 1500., "target/Courly-Signatures-15.png");
}

fn render_sheet(board: String, width: f32, path: &str) {
    let (render, _) = mail_html::render_studio(mail_html::RenderRequest {
        html: board,
        width,
        zoom: 1.,
        inline_images: Default::default(),
        remote: None,
        appearance: Default::default(),
        quote_only: false,
    });
    let width = render.tiles.first().expect("rendered board").px_width;
    let height = render.tiles.iter().map(|tile| tile.px_height).sum();
    let bytes = render
        .tiles
        .iter()
        .flat_map(|tile| tile.rgba.iter().copied())
        .collect();
    image::RgbaImage::from_raw(width, height, bytes)
        .expect("board pixels")
        .save(path)
        .expect("preview");
}
