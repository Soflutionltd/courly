//! Offline integration check. No real mail, storage, network, or foreground window.
use super::{surface::*, *};
use crate::ui::reading_pane::ReadingPaneMessage;
use crate::{
    component::Component,
    ui::sidebar::{FolderZone, Sidebar, SidebarMessage, order::SidebarEntry},
};
use iced::{Element, Size};
use rtsk::{
    db::{queries_extra::navigation::NavigationState, types::AccountScope},
    scope::ViewScope,
};
fn folder_sample() -> Sidebar {
    let mut sidebar = Sidebar::new();
    sidebar.selected_scope = ViewScope::Account("demo".into());
    let folder = |id: &str, name: &str, parent: Option<&str>| {
        serde_json::from_value(json!({"id":id,"name":name,"folderKind":"AccountFolder","unreadCount":{"general":0},"accountId":"demo","parentId":parent,"query":null})).expect("folder")
    };
    sidebar.nav_state = Some(NavigationState {
        scope: AccountScope::Single("demo".into()),
        folders: vec![
            folder("a", "Documents", None),
            folder("b", "Projets", None),
            folder("c", "Archives 2025", Some("b")),
            folder("d", "Voyages", None),
        ],
    });
    sidebar.accounts = ["demo", "team"]
        .into_iter()
        .zip(["Camille", "Studio de création et de production"])
        .enumerate()
        .map(|(index, (id, name))| crate::db::Account {
            id: id.into(),
            email: format!("{id}@example.com"),
            display_name: Some(name.into()),
            provider: "imap".into(),
            account_name: None,
            account_color: None,
            last_sync_at: None,
            token_expires_at: None,
            is_active: true,
            sort_order: i64::try_from(index).expect("account order"),
            is_deleting: false,
        })
        .collect();
    sidebar.tree = Some(crate::ui::sidebar::NavigationTree {
        all: NavigationState {
            scope: AccountScope::All,
            folders: [
                ("INBOX", 14),
                ("SENT", 0),
                ("DRAFT", 3),
                ("OUTBOX", 0),
                ("TRASH", 12),
                ("SPAM", 2),
                ("archive", 0),
                ("SNOOZED", 1),
            ]
            .into_iter()
            .map(|(id, count)| {
                serde_json::from_value(json!({
                    "id": id, "name": id, "folderKind": "Universal",
                    "unreadCount": { "universal": count },
                }))
                .expect("unified folder")
            })
            .collect(),
        },
        accounts: vec![(
            "demo".into(),
            sidebar.nav_state.clone().expect("demo folders"),
        )],
    });
    sidebar.collapsed_sections.insert("team".into());
    sidebar
        .account_issues
        .insert("team".into(), crate::ui::status_bar::AccountIssue::Paused);
    let _ = sidebar.update(SidebarMessage::AddSeparatorBelow(
        sidebar.selected_scope.clone(),
        0,
    ));
    sidebar
}

fn mail_sample() -> (
    crate::ui::thread_list::ThreadList,
    crate::ui::reading_pane::ReadingPane,
) {
    use crate::db::{Thread, ThreadAttachment, ThreadMessage};
    use crate::ui::reading_pane::ReadingPane;
    let mut list = crate::ui::thread_list::ThreadList::new();
    let mut pane = ReadingPane::new();
    let account_id = "team";
    let id = "thread";
    let sample = Thread {
        id: id.to_string(),
        account_id: account_id.to_string(),
        subject: None,
        snippet: None,
        last_message_at: None,
        message_count: 1,
        is_read: true,
        is_starred: false,
        is_replied: false,
        is_forwarded: false,
        is_undelivered: false,
        is_pinned: false,
        is_muted: false,
        is_flag_complete: false,
        has_attachments: false,
        label_paints: Vec::new(),
        from_name: None,
        from_address: None,
        to_addresses: None,
        is_local_draft: false,
        match_kind: None,
        also_matched: Vec::new(),
        folder_name: None,
        message_id: None,
        match_message_id: None,
    };
    let rows = [
        ("Camille", "Collection été"),
        ("Rivages", "La lettre de mai"),
        ("Service", "Confirmation"),
        ("Atelier", "Invitation"),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (sender, subject))| Thread {
        id: format!("thread-{index}"),
        from_name: Some(sender.to_owned()),
        subject: Some(subject.to_owned()),
        last_message_at: Some(
            jiff::Timestamp::now().as_millisecond()
                - i64::try_from(index).expect("sample index") * 3_600_000,
        ),
        snippet: Some("Voici les deux pistes pour la collection.".into()),
        is_pinned: index == 0,
        has_attachments: index == 0,
        is_read: index != 2,
        ..sample.clone()
    })
    .collect();
    list.inbox_filters = true;
    list.set_threads(rows);
    list.selected_thread = Some(0);
    pane.set_thread(list.threads.first());
    let latest = ThreadMessage {
        id: "m1".to_owned(),
        thread_id: "thread".to_owned(),
        account_id: account_id.to_owned(),
        from_name: Some("Camille".into()),
        from_address: Some("ann@example.com".to_owned()),
        to_addresses: Some(
            "first-recipient@example.com, second-recipient@example.com, Studio <team@example.com>"
                .into(),
        ),
        cc_addresses: None,
        date: None,
        subject: None,
        message_id_header: None,
        snippet: None,
        body_html: None,
        body_text: Some(
            "Bonjour,\n\nVoici les deux pistes pour la collection.\n\nBonne journée !".into(),
        ),
        is_read: true,
        is_starred: false,
        is_replied: false,
        is_forwarded: false,
        has_meeting_invite: false,
        meeting_invite_method: None,
        meeting_invite_uid: None,
        list_unsubscribe: None,
        list_unsubscribe_post: None,
        auth_results: None,
        in_junk: false,
        is_own_message: false,
    };
    pane.thread_messages.push(latest.clone());
    pane.thread_messages.push(ThreadMessage {
        id: "m2".into(),
        snippet: Some("Voici une autre idée.".into()),
        from_name: Some("Noé".into()),
        ..latest
    });
    pane.thread_attachments.push(ThreadAttachment {
        id: "pdf".into(),
        message_id: "m1".into(),
        filename: Some("Collection.pdf".into()),
        mime_type: Some("application/pdf".into()),
        size: Some(425000),
        from_name: None,
        date: None,
    });
    let _ = pane.update(ReadingPaneMessage::ToggleMessage("m2".into()));
    (list, pane)
}

struct Preview {
    mail: (
        crate::ui::thread_list::ThreadList,
        crate::ui::reading_pane::ReadingPane,
    ),
    id: window::Id,
    toolbar: crate::ui::toolbar::Toolbar,
    composer: crate::pop_out::compose::ComposeState,
    reader: crate::pop_out::message_view::MessageViewState,
    draft_ids: [window::Id; 3],
    settings: crate::ui::settings::Settings,
    library: crate::ui::side_panel::library::Browser,
    editor: Workspace,
    sidebar: Sidebar,
    panel: crate::ui::side_panel::SidePanel,
    html_widths: Vec<f32>,
    settled_frames: u8,
    step: usize,
    folder: std::path::PathBuf,
}
#[derive(Clone, Debug)]
enum Tick {
    Ready,
    Settled,
    Frame(window::Screenshot),
    Reader(ReadingPaneMessage),
    TabRendered(crate::pop_out::message_view::MessageViewMessage),
    CaptureTab,
    TabFrame(window::Screenshot),
    Probe(window::Screenshot),
    Timeout,
}
pub fn run_template_preview(description: String, folder: std::path::PathBuf) -> iced::Result {
    // The test window is invisible. Keep App Nap from delaying the frame
    // probes while preserving the existing deadline and system sleep.
    #[cfg(target_os = "macos")]
    let _capture_activity = objc2_foundation::NSProcessInfo::processInfo()
        .beginActivityWithOptions_reason(
            objc2_foundation::NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
            &objc2_foundation::NSString::from_str("Checking offline mail layouts"),
        );
    rust_i18n::set_locale("fr");
    let boot = move || {
        let ui: Value = serde_json::from_str(&description).expect("native package");
        assert_eq!(ui["component"], "studio-azur-v1");
        let (editor, _) = Workspace::new(
            json!({"mode":"library","locale":"fr","accounts":[],"templates":[],"favorites":[]}),
            ui,
        );
        let (id, task) = window::open(window::Settings {
            visible: false,
            size: Size::new(1500., 960.),
            ..Default::default()
        });
        let mail = mail_sample();
        let sidebar = folder_sample();
        let mut settings = crate::ui::settings::Settings::default();
        for (account, label) in [
            ("demo", "Studio"),
            ("demo", "Support"),
            ("team", "Other mailbox"),
        ] {
            settings
                .signatures
                .push(crate::ui::settings::SignatureEntry {
                    id: label.into(),
                    account_id: account.into(),
                    name: label.into(),
                    body_html: format!("<div>{label}</div>"),
                    body_text: Some(label.into()),
                    is_default: false,
                    is_reply_default: false,
                });
        }
        settings.active_tab = crate::ui::settings::Tab::Signatures;
        settings.managed_accounts = sidebar
            .accounts
            .iter()
            .map(|a| crate::ui::settings::ManagedAccount {
                id: a.id.clone(),
                email: a.email.clone(),
                provider: a.provider.clone(),
                account_name: None,
                account_color: None,
                display_name: a.display_name.clone(),
                last_sync_at: None,
                health: Default::default(),
            })
            .collect();
        settings.signatures[0].is_default = true;
        settings.signatures[0].is_reply_default = true;
        settings.signatures[0].body_html =
            "<p>Bien cordialement,</p><p><strong>Clara Marin</strong><br>Architecte</p>".into();
        settings.refresh_signature_selection();
        settings.extensions.templates = crate::ui::side_panel::extensions::Status::Enabled;
        for raw in [
            include_str!("../../../../extensions/templates/manifest.json"),
            include_str!("../../../../extensions/signatures/manifest.json"),
        ] {
            let manifest: crate::extension_store::Manifest =
                serde_json::from_str(raw).expect("fixture manifest");
            settings.extensions.packages.insert(
                manifest.id.clone(),
                crate::extension_store::Installed {
                    current: crate::extension_store::Entry {
                        manifest,
                        sha256: String::new(),
                    },
                    file_sha256: String::new(),
                    previous: None,
                    blocked: None,
                    enabled: true,
                },
            );
        }
        let mut reader = crate::pop_out::message_view::MessageViewState::from_thread_message(
            &mail.1.thread_messages[0],
            rtsk::generation::GenerationCounter::new().next(),
            None,
            crate::pop_out::message_view::RenderingMode::PlainText,
            None,
        );
        reader.subject = Some("Project update".into());
        reader.verification_code = Some("482913".into());
        let _timer = reader.code_copied.confirm(());
        reader
            .body_text
            .clone_from(&mail.1.thread_messages[0].body_text);
        (
            Preview {
                id,
                editor,
                toolbar: Default::default(),
                composer: {
                    let mut compose = crate::pop_out::compose::ComposeState::new(&sidebar.accounts);
                    compose.inline = true;
                    compose.from_dropdown_open = true;
                    compose.ai_enabled = true;
                    compose.subject = "Summer schedule".into();
                    compose
                },
                draft_ids: std::array::from_fn(|_| window::Id::unique()),
                settings,
                library: Default::default(),
                sidebar,
                panel: crate::ui::side_panel::SidePanel::new(false, Default::default()),
                mail,
                reader,
                html_widths: Vec::new(),
                settled_frames: 0,
                step: 0,
                folder: folder.clone(),
            },
            Task::batch([
                task.map(|_| Tick::Ready),
                Task::perform(
                    async {
                        // Same per-frame budget as the original nine-frame sequence.
                        let screens = u32::try_from(SCREENS.len()).expect("screen count");
                        tokio::time::sleep(std::time::Duration::from_secs(30) * screens / 9).await;
                    },
                    |_| Tick::Timeout,
                ),
            ]),
        )
    };
    let mut app = iced::daemon(boot, update, view)
        .theme(|state: &Preview, _| {
            if state.settings.theme == "Dark" {
                crate::ui::theme::dark_theme()
            } else {
                crate::ui::theme::light_theme()
            }
        })
        .default_font(crate::font::text());
    for font in crate::font::load() {
        app = app.font(font);
    }
    app.run()
}
const SCREENS: &[&str] = &[
    "library",
    "studio",
    "image",
    "shrinking",
    "enlarging",
    "released",
    "masthead",
    "deselected",
    "rich",
    "mobile",
    "exit",
    "folders",
    "inside",
    "edge",
    "draft-tabs",
    "tab-menu",
    "extension-store",
    "reader-tab",
    "extensions-wide",
    "extensions-compact",
    "settings-signatures",
    "motion-before",
    "motion-opening",
    "motion-open",
    "motion-closing",
    "motion-closed",
    "today",
    "notes",
    "newsletters",
    "reply-archive",
    "panel-laptop",
    "panel-narrow",
    "panel-desktop",
    "panel-small",
    "panel-minimum",
    "panel-wide",
    "search-local",
    "search-provider",
    "search-empty",
    "draft-columns",
    "html-before",
    "html-open",
    "html-closed",
    "message-actions",
    "message-confirmed",
    "message-settled",
    "compose-file",
    "compose-empty",
    "compose-recovery",
    "compose-more",
    "compose-custom",
    "compose-book",
    "compose-priority",
    "compose-emoji",
    "compose-priority-menu",
    "compose-priority-low",
    "compose-priority-normal",
    "outgoing-reply",
    "assistant-history",
    "thunderbird-settings",
    "preview-on",
    "preview-off",
    "preview-settings",
    "dark-tabs",
    "black-appearance",
    "white-appearance",
    "assistant-log-button",
    "assistant-log-narrow",
    "assistant-log-empty",
    "font-compose",
    "font-sent",
    "tab-quotes-folded",
    "tab-quotes-expanded",
    "assistant-permissions",
    "assistant-trust-confirmation",
    "assistant-connections",
    "assistant-requests",
    "restore-backup",
];

fn update(state: &mut Preview, event: Tick) -> Task<Tick> {
    use crate::handlers::pop_out::message_view::handle_message_view_update;
    use crate::pop_out::message_view::{MessageViewMessage, RenderingMode};
    let id = state.id;
    match event {
        Tick::TabRendered(message) => {
            let _ = handle_message_view_update(state.draft_ids[2], &mut state.reader, message);
            assert_eq!(state.reader.html_body.quote_count(), 2);
            assert!(state.reader.open_quotes.is_empty());
            use crate::handlers::pop_out::message_view::quote_file_lookups;
            let reader = &mut state.reader;
            let lookups = quote_file_lookups(reader);
            assert!(lookups.iter().any(|lookup| lookup.position == 0));
            assert!(quote_file_lookups(reader).is_empty());
            let file = mail_sample().1.thread_attachments.remove(0);
            let original = crate::db::ThreadAttachment {
                id: "original-pdf".into(),
                message_id: "m2".into(),
                filename: Some("Original.pdf".into()),
                ..file.clone()
            };
            for event in [
                MessageViewMessage::QuoteFiles(reader.generation, 0, vec![original]),
                MessageViewMessage::AttachmentsLoaded(reader.generation, Ok(vec![file])),
            ] {
                let _ = handle_message_view_update(state.draft_ids[2], reader, event);
            }
            Task::done(Tick::CaptureTab)
        }
        // Resize events also produce Ready ticks. Only the completed
        // render and the explicit toggle may advance these two captures.
        Tick::CaptureTab => Task::perform(
            async { tokio::time::sleep(std::time::Duration::from_millis(450)).await },
            std::convert::identity,
        )
        .then(move |()| window::screenshot(id))
        .map(Tick::TabFrame),
        Tick::Ready | Tick::Settled | Tick::Frame(_) if state.step >= 71 => Task::none(),
        Tick::Reader(message) => {
            if let ReadingPaneMessage::HtmlBodyRendered { inputs, body, .. } = &message {
                assert!(body.is_some());
                state.html_widths.push(inputs.width);
            }
            state.mail.1.update(message).0.map(Tick::Reader)
        }
        Tick::Ready if matches!(state.step, 40..=42) => Task::perform(
            async { tokio::time::sleep(std::time::Duration::from_millis(12)).await },
            std::convert::identity,
        )
        .then(move |()| window::screenshot(id))
        .map(Tick::Probe),
        Tick::Probe(frame) => {
            assert!(
                state.html_widths.len() <= state.step - 39,
                "Extra HTML render: {:?}",
                state.html_widths
            );
            // The green block spans the shared viewport before and after reflow.
            let scale = frame.size.width / 1500;
            let marker = ((350 * scale * frame.size.width + 900 * scale) * 4) as usize;
            let color = &frame.rgba[marker..marker + 3];
            let visible = color[1] > 100 && color[0] < 60 && color[2] < 125;
            // Do not start the panel test until the initial, progressive
            // paint has appeared. Thereafter every sample must contain it.
            if state.step == 40 && state.settled_frames == 0 && !visible {
                return Task::done(Tick::Ready);
            }
            assert!(
                visible,
                "HTML disappeared during step {} at widths {:?}: {color:?}",
                state.step, state.html_widths
            );
            if state.html_widths.len() == state.step - 39 {
                state.settled_frames += 1;
            }
            if state.settled_frames < 4 {
                return Task::done(Tick::Ready);
            }
            Task::done(Tick::Frame(frame))
        }
        // An invisible window needs one frame for uploads, then a fresh layout.
        Tick::Ready if matches!(state.step, 22 | 24) => Task::perform(
            async { tokio::time::sleep(std::time::Duration::from_millis(32)).await },
            std::convert::identity,
        )
        .then(move |()| window::screenshot(id))
        .map(Tick::Frame),
        Tick::Ready => Task::perform(
            async { tokio::time::sleep(std::time::Duration::from_millis(450)).await },
            std::convert::identity,
        )
        .then(move |()| window::screenshot(id))
        .map(|_| Tick::Settled),
        Tick::Settled => Task::perform(
            async { tokio::time::sleep(std::time::Duration::from_millis(450)).await },
            std::convert::identity,
        )
        .then(move |()| window::screenshot(id))
        .map(Tick::Frame),
        Tick::Timeout => panic!("Native editor timeout"),
        Tick::Frame(frame) | Tick::TabFrame(frame) => {
            assert!(
                frame
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[0] < 180 && p[3] > 0)
            );
            let pixels = image::RgbaImage::from_raw(
                frame.size.width,
                frame.size.height,
                frame.rgba.to_vec(),
            )
            .expect("pixels");
            if matches!(state.step, 11 | 12) {
                // Each handle ends with exactly one point of ink, including on hover.
                let scale = frame.size.width / 1500;
                let middle = frame.size.height / 2;
                for start in [248, 722] {
                    let end = (start + 6) * scale;
                    let surface = pixels.get_pixel(start * scale - 1, middle);
                    let edge = pixels.get_pixel(end - 1, middle);
                    assert_ne!(edge, surface);
                    for column in start * scale..end {
                        assert_eq!(
                            pixels.get_pixel(column, middle),
                            if column < end - scale { surface } else { edge },
                            "Misaligned mail divider at column {column}"
                        );
                    }
                    let adjacent = pixels.get_pixel(end, middle);
                    assert_ne!(adjacent, surface);
                    assert_ne!(adjacent, edge);
                }
            }
            if (43..=45).contains(&state.step) {
                // In the message action area, only the confirmed frame is green.
                let scale = frame.size.width / 1500;
                let highlight = pixels.enumerate_pixels().any(|(column, line, pixel)| {
                    column > 1200 * scale
                        && line > 210 * scale
                        && line < 320 * scale
                        && pixel[1].saturating_sub(pixel[0]) > 45
                        && pixel[1].saturating_sub(pixel[2]) > 45
                });
                assert_eq!(highlight, state.step == 44);
            }
            if state.step == 39 {
                // In the 1450-point workspace the panel starts with its resize handle.
                let scale = frame.size.width / 1500;
                let middle = frame.size.height / 2;
                let start = (1450 - 252 - 6) * scale;
                let white = pixels.get_pixel(start - 1, middle);
                let edge = pixels.get_pixel(start, middle);
                assert_ne!(edge, white);
                // Four fields between the ribbon divider and the attachment list.
                let separators: Vec<_> = (110 * scale..300 * scale)
                    .filter(|&y| {
                        pixels.get_pixel(1050 * scale, y) != white
                            && pixels.get_pixel(1050 * scale, y - 1) == white
                    })
                    .collect();
                assert_eq!(separators.len(), 5);
                for pair in separators.windows(2) {
                    assert_eq!(pair[1] - pair[0], 42 * scale, "Uneven draft rows");
                }
                for column in start..=start + 6 * scale {
                    assert_eq!(
                        pixels.get_pixel(column, middle),
                        if column < start + scale { edge } else { white },
                        "Unexpected band beside the templates panel at {column}"
                    );
                }
            }
            let pixels = image::DynamicImage::ImageRgba8(pixels).thumbnail(1500, 960);
            pixels
                .save(state.folder.join(format!("{}.png", SCREENS[state.step])))
                .expect("capture");
            if matches!(state.step, 1 | 2 | 3 | 4 | 5 | 6 | 7 | 9) {
                let artwork = pixels.crop_imm(650, 310, 120, 55).to_rgb8();
                assert!(
                    artwork
                        .pixels()
                        .filter(|pixel| pixel[0].abs_diff(pixel[2]) > 25)
                        .count()
                        > 900,
                    "Missing artwork in {}",
                    SCREENS[state.step]
                );
            }
            if matches!(state.step, 3 | 4) {
                let edge = if state.step == 3 { 840 } else { 985 };
                let sample = pixels.crop_imm(edge, 330, 42, 75).to_rgb8();
                assert!(
                    sample
                        .pixels()
                        .filter(|pixel| pixel[0].abs_diff(pixel[2]) > 25)
                        .count()
                        > 900,
                    "Blank image inside the moving right handle"
                );
                if state.step == 3 {
                    let outside = pixels.crop_imm(930, 330, 70, 75).to_rgb8();
                    assert!(
                        outside
                            .pixels()
                            .all(|p| p[0] > 245 && p[1] > 245 && p[2] > 245),
                        "Old image still visible outside the shrinking frame"
                    );
                }
            }
            let editor = &mut state.editor;
            match state.step {
                0 => {
                    let _task = editor.update(Action::Open(1, 0));
                    assert!(!editor.draft.name.is_empty());
                    editor.render_now();
                    let _task = editor.update(Action::Select(
                        editor
                            .nodes
                            .iter()
                            .position(|node| node.tag == "p")
                            .expect("paragraph in starter"),
                    ));
                    let _task = editor.update(Action::EndEdit);
                }
                1 => {
                    let _task = editor.update(Action::Select(
                        editor
                            .nodes
                            .iter()
                            .position(super::document::Node::image)
                            .expect("photograph in starter"),
                    ));
                    assert!(editor.area().is_some_and(|area| area.width >= 639.));
                }
                2 => {
                    let _ = editor.update(Action::Pointer(iced::Point::new(640., 240.)));
                    let _ = editor.update(Action::Resize(1, 1));
                    let _ = editor.update(Action::Pointer(iced::Point::new(480., 180.)));
                }
                3 => {
                    let _ = editor.update(Action::Release);
                    editor.render_now();
                    let _ = editor.update(Action::Resize(1, 1));
                    let _ = editor.update(Action::Pointer(iced::Point::new(630., 236.)));
                }
                4 => {
                    let _ = editor.update(Action::Release);
                    editor.render_now();
                }
                5 => {
                    let title = editor
                        .nodes
                        .iter()
                        .position(|node| {
                            node.tag == "div"
                                && editor.draft.html[node.inner.clone()].starts_with("Rivages")
                        })
                        .expect("masthead");
                    let _ = editor.update(Action::Select(title));
                    assert!(!editor.editing);
                }
                6 => {
                    let _ = editor.update(Action::Deselect);
                    assert!(editor.selected.is_none());
                }
                7 => {
                    let _task = editor.update(Action::Mode(Mode::Rich));
                    let body = &mut editor.editor.body;
                    let title = body
                        .document
                        .blocks
                        .iter()
                        .position(|block| block.flattened_text() == "Un été à Calvi")
                        .expect("text heading");
                    assert!(!body.to_html().contains("<img"));
                    assert!(!body.to_html().contains("<table"));
                    body.set_selection(rte::DocSelection::range(
                        rte::DocPosition::new(title, 0),
                        rte::DocPosition::new(title, 6),
                    ));
                    body.perform(rte::Action::Focus);
                }
                8 => {
                    let _task = editor.update(Action::Mobile(true));
                    let _task = editor.update(Action::Preview);
                    editor.render_now();
                }
                9 => {
                    let _task = editor.update(Action::Preview);
                    let _task = editor.update(Action::Name("Essai".into()));
                    let _task = editor.update(Action::Exit(true));
                    assert!(editor.exit == Some(true));
                }
                10 => {}
                11 => {
                    let scope = state.sidebar.selected_scope.clone();
                    let _ = state.sidebar.update(SidebarMessage::RowPress(
                        scope.clone(),
                        SidebarEntry::Folder("d".into()),
                    ));
                    let _ = state.sidebar.update(SidebarMessage::FolderZoneEnter(
                        scope,
                        "b".into(),
                        FolderZone::Inside,
                    ));
                }
                12 => {
                    let _ = state.sidebar.update(SidebarMessage::FolderZoneEnter(
                        state.sidebar.selected_scope.clone(),
                        "b".into(),
                        FolderZone::Before,
                    ));
                }
                13..=15 | 17 | 19 | 22 | 24 => {}
                16 => state.sidebar.focus_open = true,
                20 => {
                    let _ = state.sidebar.update(SidebarMessage::DragCancel);
                    let _ = state
                        .sidebar
                        .update(SidebarMessage::ToggleFolderExpand("b".into()));
                }
                21 | 23 => {
                    state.panel.set_open(state.step == 21);
                    let _ = state
                        .sidebar
                        .update(SidebarMessage::ToggleFolderExpand("b".into()));
                    let _ = state.mail.1.update(
                        crate::ui::reading_pane::ReadingPaneMessage::ToggleMessage("m2".into()),
                    );
                }
                25 => {
                    state.panel.set_open(true);
                    state.settings.extensions.calendar = true;
                    state.sidebar.focus_open = true;
                    state
                        .sidebar
                        .focus
                        .apply(crate::ui::sidebar::focus::Change::Select(Some(
                            crate::ui::sidebar::focus::Profile::Work,
                        )));
                    state.panel.my_day.daily.commitments = Some(Ok(Default::default()));
                    let row = &mut state.mail.0.threads[2];
                    row.subject = Some("Your verification code".into());
                    row.snippet = Some("Your verification code is 123456".into());
                    row.last_message_at = Some(jiff::Timestamp::now().as_millisecond());
                }
                26 => {
                    use crate::ui::side_panel::daily::{Note, Page, Status};
                    let daily = &mut state.panel.my_day.daily;
                    daily.page = Some(Page::Note);
                    daily.selected = Some("example".into());
                    daily.notes.insert(
                        "example".into(),
                        Note {
                            subject: "Collection".into(),
                            body: service_api::RedactedString::new("Follow up on Monday"),
                            status: Status::Saved,
                        },
                    );
                }
                27 => {
                    state.panel.my_day.daily.page = Some(crate::ui::side_panel::daily::Page::News);
                    state
                        .settings
                        .subscriptions
                        .push(crate::ui::settings::Subscription {
                            account_id: "demo".into(),
                            account_email: "demo@example.com".into(),
                            address: "letter@example.org".into(),
                            name: None,
                            count: 21,
                            read_count: 1,
                            message_id: "example".into(),
                            method: crate::unsubscribe::UnsubscribeMethod::Page {
                                url: "https://example.org".into(),
                            },
                            status: crate::unsubscribe::UnsubscribeStatus::Ready,
                        });
                }
                28 => {
                    state.sidebar.focus_open = false;
                    state.composer.from_dropdown_open = false;
                    state
                        .composer
                        .attachments
                        .push(crate::pop_out::compose::ComposeAttachment {
                            name: "Schedule.pdf".into(),
                            mime_type: "application/pdf".into(),
                            data: crate::pop_out::compose::AttachmentData::Memory(
                                std::sync::Arc::new(vec![0; 1024]),
                            ),
                            delivery: service_api::AttachmentDelivery::Attached,
                            cloud_host: service_api::CloudAttachmentHost::Auto,
                        });
                    state.composer.mode = crate::pop_out::compose::ComposeMode::Reply {
                        original_subject: "Collection".into(),
                    };
                    state.composer.reply_account_id = Some("demo".into());
                    state.composer.reply_thread_id = Some("example".into());
                }
                29 => {
                    state.panel.my_day.daily.page = None;
                    let (list, reader) = &mut state.mail;
                    list.threads[0].subject = Some("Collection printemps été, confirmation de la commande et des détails de livraison".into());
                    let messages = std::mem::take(&mut reader.thread_messages);
                    reader.set_thread(list.threads.first());
                    reader.thread_messages = messages;
                    reader.thread_messages[0].date = Some(jiff::Timestamp::now().as_millisecond());
                    reader.thread_messages[0].from_name =
                        Some("Service de préparation des commandes".into());
                    reader.thread_messages[0].from_address =
                        Some("confirmation.commandes@example.com".into());
                }
                30..=34 => {}
                35 => {
                    state.panel.set_open(false);
                    let (list, reader) = &mut state.mail;
                    list.mode = crate::ui::thread_list::ThreadListMode::Search;
                    list.search_covers_all = true;
                    list.server_search = crate::ui::thread_list::ServerSearchStatus::Running;
                    reader.set_thread(None);
                }
                36 => state.mail.0.set_threads(Vec::new()),
                37 => state.mail.0.server_search = crate::ui::thread_list::ServerSearchStatus::Idle,
                38 => {
                    use crate::ui::side_panel::{Module, SidePanel};
                    state.panel = SidePanel::new(true, Module::Templates);
                    state.settings.extensions.pinned = true;
                    state.mail = mail_sample();
                    for thread in &mut state.mail.0.threads[1..=2] {
                        thread.from_name = None;
                        thread.from_address = Some("team@example.org".into());
                    }
                    state.composer =
                        crate::pop_out::compose::ComposeState::new(&state.sidebar.accounts);
                    state.composer.inline = true;
                    state.composer.show_cc = true;
                    state.composer.subject = "Summer schedule".into();
                    state.composer.attachments = (1..=6)
                        .map(|number| crate::pop_out::compose::ComposeAttachment {
                            name: format!("Document-{number}.pdf"),
                            mime_type: "application/pdf".into(),
                            data: crate::pop_out::compose::AttachmentData::Memory(
                                std::sync::Arc::new(vec![0; 1024]),
                            ),
                            delivery: service_api::AttachmentDelivery::Attached,
                            cloud_host: service_api::CloudAttachmentHost::Auto,
                        })
                        .collect();
                }
                39 => {
                    state.panel = crate::ui::side_panel::SidePanel::new(false, Default::default());
                    let mut sample = state.mail.1.thread_messages[0].clone();
                    sample.body_html = Some(
                        r#"<div style="background:#168555;height:850px">Resize check</div>"#.into(),
                    );
                    state.mail.1.load_thread_detail(crate::db::AppThreadDetail {
                        card_states: Default::default(),
                        thread_id: sample.thread_id.clone(),
                        account_id: sample.account_id.clone(),
                        subject: Some("Resize check".into()),
                        is_starred: false,
                        messages: vec![sample],
                        labels: vec![],
                        attachments: vec![],
                        inline_images: Default::default(),
                    });
                }
                40 | 41 => {
                    assert_eq!(
                        state.html_widths.len(),
                        state.step - 39,
                        "{:?}",
                        state.html_widths
                    );
                    state.settled_frames = 0;
                    state.panel.set_open(state.step == 40);
                }
                42 => {
                    assert_eq!(state.html_widths.len(), 3);
                    assert!(state.html_widths[1] < state.html_widths[0]);
                    assert_eq!(state.html_widths[2], state.html_widths[0]);
                    state.mail = mail_sample();
                    let mut sample = state.mail.1.thread_messages[0].clone();
                    sample.date = Some(jiff::Timestamp::now().as_millisecond());
                    sample.body_text = Some("Your verification code is 482913.".into());
                    sample.list_unsubscribe = Some("<https://example.org/leave>".into());
                    state.mail.1.load_thread_detail(crate::db::AppThreadDetail {
                        card_states: Default::default(),
                        thread_id: sample.thread_id.clone(),
                        account_id: sample.account_id.clone(),
                        subject: Some("Message actions".into()),
                        is_starred: false,
                        messages: vec![sample],
                        labels: vec![],
                        attachments: vec![],
                        inline_images: Default::default(),
                    });
                    assert!(state.mail.1.offers_unsubscribe());
                }
                43 => {
                    let pane = &mut state.mail.1;
                    let message = pane.thread_messages[0].clone();
                    let timer = pane.finish_unsubscribe(
                        &message.account_id,
                        &message.id,
                        crate::unsubscribe::UnsubscribeStatus::Done,
                    );
                    state.step += 1;
                    return Task::batch([Task::done(Tick::Ready), timer.map(Tick::Reader)]);
                }
                44 => {
                    state.step += 1;
                    return Task::perform(
                        async { tokio::time::sleep(std::time::Duration::from_secs(2)).await },
                        |()| Tick::Ready,
                    );
                }
                45 => {
                    assert!(state.mail.1.unsubscribe_from_open_thread().is_none());
                    state.composer.ai_enabled = true;
                    state.composer.attachments.truncate(1);
                    state.composer.missing_draft_files = true;
                }
                46 => state.composer.attachments.clear(),
                47 => state.composer.missing_files_dialog_open = true,
                48 => {
                    state.composer.missing_files_dialog_open = false;
                    state.composer.missing_draft_files = false;
                    state
                        .composer
                        .format_bar
                        .toggle(crate::ui::widgets::FormatMenu::More);
                }
                49 => {
                    use crate::pop_out::compose::extras::{self, Event, tools::Change};
                    extras::update(&mut state.composer, Event::Tools(Change::Open));
                }
                50 => {
                    use crate::pop_out::compose::{
                        RecipientField,
                        extras::{self, Contact, Event},
                    };
                    let composer = &mut state.composer;
                    composer.extras.cancel();
                    let request = extras::open_book(composer, RecipientField::Cc);
                    let contacts = ["Alex Morgan", "Sam Miller", "Jamie Ellis", "Charlie Parker"]
                        .iter()
                        .enumerate()
                        .map(|(index, name)| Contact {
                            name: name.to_string(),
                            email: format!("contact{index}@example.org"),
                            account: None,
                            company: "Example".into(),
                            phone: String::new(),
                            search: name.to_lowercase(),
                        })
                        .collect();
                    extras::update(
                        composer,
                        Event::Loaded(request, Ok(std::sync::Arc::new(contacts))),
                    );
                    extras::update(composer, Event::View(1));
                    extras::update(composer, Event::Add(1));
                }
                51 => {
                    use crate::pop_out::compose::extras::{self, Event};
                    extras::update(&mut state.composer, Event::Done);
                    extras::update(
                        &mut state.composer,
                        Event::Priority(Some(types::ImportanceLevel::High)),
                    );
                    state.composer.body =
                        rte::EditorState::from_html("<p>H<sub>2</sub>O &amp; m<sup>2</sup></p>");
                    state
                        .composer
                        .body
                        .perform(rte::Action::Edit(rte::EditAction::ToggleQuote));
                }
                52 => state.composer.emoji_picker_open = true,
                53 => {
                    use crate::pop_out::compose::extras::{self, Event};
                    extras::update(&mut state.composer, Event::PriorityMenu(true));
                }
                54 => {
                    use crate::pop_out::compose::extras::{self, Event};
                    extras::update(
                        &mut state.composer,
                        Event::Priority(Some(types::ImportanceLevel::Low)),
                    );
                }
                55 => {
                    use crate::pop_out::compose::extras::{self, Event};
                    extras::update(&mut state.composer, Event::Priority(None));
                    extras::update(&mut state.composer, Event::PriorityMenu(true));
                }
                56 => {
                    state.mail = mail_sample();
                    let mut reply = crate::pop_out::compose::ComposeState::new(&[]);
                    reply.body = rte::EditorState::from_html(
                        "<p>Merci, je vous confirme le rendez-vous de <strong>jeudi</strong>.</p>",
                    );
                    reply.signature = crate::pop_out::compose::HtmlBlock::signature(
                        "<p>Bien cordialement,</p><table><tr><td style='border-left:3px solid #347466;padding-left:12px'><strong>Alex Martin</strong><br>Studio Azur<br><a href='mailto:alex@example.com'>alex@example.com</a></td></tr></table>",
                    );
                    state.mail.1.preview_reply(
                        "sample".into(),
                        "demo".into(),
                        "team".into(),
                        "thread-0".into(),
                        "alex@example.com".into(),
                        &reply,
                    );
                }
                57 => {
                    state.settings.active_tab = crate::ui::settings::Tab::Ai;
                    state.settings.agents.loaded = true;
                    state
                        .settings
                        .agents
                        .ack
                        .log
                        .push(service_api::AgentLogRow {
                            id: 1,
                            created_at: jiff::Timestamp::now().as_millisecond(),
                            client: "Assistant".into(),
                            tool: "move_messages".into(),
                            account_id: Some("team".into()),
                            summary: format!("action=archive thread_id={}", "Aa09".repeat(90)),
                            outcome: "ok".into(),
                            error: None,
                            duration_ms: 1,
                            can_undo: true,
                            undo_draft_id: None,
                        });
                    let _ = state
                        .settings
                        .update(crate::ui::settings::SettingsMessage::SelectTab(
                            crate::ui::settings::Tab::AssistantLog,
                        ));
                }
                58 => {}
                59 => {
                    state.mail = mail_sample();
                    state.panel.set_open(false);
                }
                60 => {
                    state.settings.toggle_message_preview();
                    state.mail.0.show_message_preview = state.settings.show_message_preview;
                }
                61 => state.settings.active_tab = crate::ui::settings::Tab::Layout,
                62 => state.settings.set_theme("Dark".into()),
                63 => {
                    state.settings.active_tab = crate::ui::settings::Tab::Appearance;
                    #[cfg(target_os = "macos")]
                    {
                        state.settings.begin_editing();
                        let _ = state.settings.update(
                            crate::ui::settings::SettingsMessage::ToggleMenuBarIcon(true),
                        );
                    }
                    state.settings.open_select = Some(crate::ui::settings::SelectField::Theme);
                }
                64 => {
                    let _ =
                        state
                            .settings
                            .update(crate::ui::settings::SettingsMessage::ThemeChanged(
                                "Light".into(),
                            ));
                    #[cfg(target_os = "macos")]
                    {
                        let _ = state.settings.update(
                            crate::ui::settings::SettingsMessage::ToggleMenuBarIcon(false),
                        );
                        assert!(!state.settings.show_menu_bar_icon);
                    }
                    assert_eq!(state.settings.theme, "Light");
                    assert!(state.settings.open_select.is_none());
                }
                65..=67 => {
                    use crate::ui::settings::{SettingsMessage, Tab};
                    let tab = match state.step {
                        65 => {
                            state.settings.agents.ack.approvals.push(
                                service_api::AgentApprovalRow {
                                    id: 2,
                                    created_at: jiff::Timestamp::now().as_millisecond(),
                                    client: "Assistant".into(),
                                    tool: "move_messages".into(),
                                    account_email: Some("team@example.com".into()),
                                    count: Some(1),
                                    target: None,
                                    items: vec!["LongSubject".repeat(18)],
                                    body: None,
                                    variant: Some("archive".into()),
                                    status: service_api::ApprovalStatus::Pending,
                                    decided_at: None,
                                    error: None,
                                },
                            );
                            Tab::Ai
                        }
                        66 => Tab::AssistantLog,
                        _ => {
                            state.settings.agents.ack.log.clear();
                            Tab::AssistantLog
                        }
                    };
                    let _ = state.settings.update(SettingsMessage::SelectTab(tab));
                    assert_eq!(state.settings.active_tab, tab);
                }
                68 => {
                    crate::ui::widgets::set_mail_font_defaults(rte::MailFont::from_settings(
                        Some("Avenir Next"),
                        Some("14"),
                    ));
                    state.composer =
                        crate::pop_out::compose::ComposeState::new(&state.sidebar.accounts);
                    state.composer.inline = true;
                    state.composer.subject = "Project update".into();
                    state.composer.body = rte::EditorState::from_html(
                        "<p>Thank you for confirming the meeting on Thursday.</p>",
                    );
                }
                69 => {
                    state.mail = mail_sample();
                    let mut sent = state.mail.1.thread_messages[0].clone();
                    sent.is_own_message = true;
                    let (html, plain) = state.composer.outgoing_body();
                    assert!(html.contains("font-size:14pt"));
                    sent.body_html = Some(html);
                    sent.body_text = Some(plain);
                    state.mail.1.load_thread_detail(crate::db::AppThreadDetail {
                        card_states: Default::default(),
                        thread_id: sent.thread_id.clone(),
                        account_id: sent.account_id.clone(),
                        subject: Some("Project update".into()),
                        is_starred: false,
                        messages: vec![sent],
                        labels: vec![],
                        attachments: vec![],
                        inline_images: Default::default(),
                    });
                }
                70 => {
                    crate::ui::mail_body::set_reader_addresses(std::iter::once(
                        "alex@example.org".into(),
                    ));
                    let html = r#"<p>Current answer</p>
                        <p><b>De :</b> Alex [mailto:alex@example.org]<br>
                        <b>Envoyé :</b> jeudi 3 décembre 2026 à 12:35<br>
                        <b>Pour :</b> team@example.org<br>
                        <b>Objet :</b> Review</p><hr>
                        <p style="font-family:Avenir Next;font-size:14pt">Thank you for confirming the meeting on Thursday.</p>
                        <div class="gmail_quote"><div class="gmail_attr">On Dec 2, 2026 at 11:15 Sam &lt;sam@example.org&gt; wrote:</div>
                        <blockquote class="gmail_quote">First message</blockquote></div>"#;
                    let reader = &mut state.reader;
                    reader.rendering_mode = RenderingMode::SimpleHtml;
                    let _ = handle_message_view_update(
                        state.draft_ids[2],
                        reader,
                        MessageViewMessage::BodyLoaded(
                            reader.generation,
                            Ok((None, Some(html.into()))),
                        ),
                    );
                    reader.html_body.set_width(1350.0);
                    let inputs = reader.html_body.start().expect("tab width");
                    state.step += 1;
                    return Task::perform(
                        crate::ui::mail_body::render(html.into(), inputs, Default::default()),
                        move |body| {
                            Tick::TabRendered(MessageViewMessage::HtmlBodyRendered { inputs, body })
                        },
                    );
                }
                71 | 72 => {
                    let reader = &mut state.reader;
                    let _ = handle_message_view_update(
                        state.draft_ids[2],
                        reader,
                        MessageViewMessage::ToggleQuote(0),
                    );
                    assert!(!reader.open_quotes.contains(&1));
                    assert_eq!(reader.open_quotes.contains(&0), state.step == 71);
                    if state.step == 72 {
                        let settings = &mut state.settings;
                        settings.active_tab = crate::ui::settings::Tab::Ai;
                        settings.agents.page = crate::ui::settings::AssistantPage::Permissions;
                        settings.agents.access = Some("individual".into());
                        settings.agents.ack.policies = vec![service_api::AgentPolicyRow {
                            account_id: "team".into(),
                            email: "team@example.com".into(),
                            level: service_api::AgentLevel::Drafts,
                            rights: service_api::AgentRights::default(),
                            assistants: Default::default(),
                        }];
                        settings.agent_server = Some(service_api::McpStatusAck {
                            enabled: true,
                            state: service_api::McpServerState::Running,
                            port: 47831,
                            url: "http://127.0.0.1:47831/mcp".into(),
                            accesses: vec![service_api::McpAccess {
                                id: "individual".into(),
                                name: "Claude Desktop".into(),
                                client: Some("claude-desktop".into()),
                                created_at: 1700000000000,
                                last_used_at: None,
                            }],
                            shared_token: false,
                            new_token: None,
                            last_call_at: None,
                            last_client: None,
                        });
                        use crate::agent_connect::{AgentApp, AgentLink};
                        settings.agent_links = vec![
                            (AgentApp::ClaudeDesktop, AgentLink::Connected, true),
                            (AgentApp::Codex, AgentLink::ViaHub, true),
                            (AgentApp::Cursor, AgentLink::Available, false),
                            (AgentApp::ClaudeCode, AgentLink::Missing, false),
                        ];
                    }
                    state.step += 1;
                    return Task::done(Tick::CaptureTab);
                }
                73..=75 => {
                    use crate::ui::settings::{AgentsMsg, AssistantPage, SettingsMessage};
                    let action = match state.step {
                        73 => AgentsMsg::Trust("team".into(), true),
                        74 => {
                            state.settings.theme = "Dark".into();
                            AgentsMsg::Page(AssistantPage::Connections)
                        }
                        _ => AgentsMsg::Page(AssistantPage::Requests),
                    };
                    let (_, event) = state.settings.update(SettingsMessage::Agents(action));
                    assert!(event.is_none());
                    assert_eq!(state.settings.agents.confirming.is_some(), state.step == 73);
                    state.step += 1;
                    return Task::done(Tick::CaptureTab);
                }
                76 => {
                    let settings = &mut state.settings;
                    settings.theme = "Light".into();
                    settings.active_tab = crate::ui::settings::Tab::Migration;
                    for account in &mut settings.managed_accounts {
                        account.provider = "imap".into();
                    }
                    let point = |date: &str, complete| service_api::BackupPoint {
                        label: "team@example.com".into(),
                        archives: vec![format!("/backups/{date}.zip")],
                        from: format!("{date} 09:00"),
                        to: format!("{date} 09:00"),
                        complete,
                        bytes: 1_288_490_188,
                    };
                    settings.apply_restore_points(Ok(vec![
                        point("2026-12-20", false),
                        point("2026-11-30", true),
                    ]));
                    settings.apply_import(Ok(service_api::MigrationImportAck {
                        migration_id: None,
                        refused: Some(service_api::ImportRefusal::WrongPassword),
                    }));
                    let folder = |name: &str, filed, known| service_api::MigrationFolderSummary {
                        name: name.into(),
                        messages: 1200,
                        saved: 0,
                        filed,
                        skipped: 2,
                        already_there: known,
                        target_count_before: None,
                        target_count_after: None,
                    };
                    settings.apply_migrations(Ok(vec![service_api::MigrationSummary {
                        migration_id: "import".into(),
                        source_account_id: String::new(),
                        imported_from: Some("Archive.pst".into()),
                        target_account_id: settings.managed_accounts.first().map(|a| a.id.clone()),
                        direct: true,
                        phase: service_api::MigrationPhase::Restoring,
                        running: true,
                        error_kind: None,
                        error: None,
                        created_at: 1_700_000_000,
                        total_bytes: 0,
                        saved_bytes: 0,
                        disk_free_bytes: None,
                        folders: vec![folder("INBOX", 640, 310), folder("Clients/2026", 0, 1200)],
                    }]));
                    state.step += 1;
                    return window::resize(id, Size::new(1500., 2400.))
                        .chain(Task::done(Tick::CaptureTab));
                }
                77 => return window::close(id).chain(iced::exit()),
                18 => {
                    state
                        .toolbar
                        .update(crate::ui::toolbar::ToolbarMessage::ToggleExtensions);
                }
                _ => {
                    return window::resize(id, Size::new(900., 640.))
                        .chain(window::close(id))
                        .chain(iced::exit());
                }
            }
            state.step += 1;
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
        iced::widget::text_input(
            "Rechercher",
            if (36..=38).contains(&state.step) {
                "sender@example.org"
            } else {
                ""
            },
        )
        .size(crate::ui::layout::TEXT_MD)
        .padding(crate::ui::layout::PAD_INPUT)
        .style(crate::ui::theme::TextInputClass::TitleSearch.style())
        .on_input(|_| Message::SearchClear)
        .into(),
        false,
    );
    let extensions = state.step == 16;
    let reading_tab = matches!(state.step, 17 | 71 | 72);
    let tabs = if state.step >= 14 {
        chrome::WorkspaceTabs {
            drafts: vec![
                (state.draft_ids[0], &state.composer.subject),
                (state.draft_ids[1], ""),
            ],
            readers: vec![(state.draft_ids[2], "Project update")],
            reader: reading_tab.then_some(state.draft_ids[2]),
            current: (!reading_tab).then_some(state.draft_ids[0]),
            calendar: true,
            library: true,
            menu: state.step == 15,
        }
    } else {
        Default::default()
    };
    let bar = chrome::workspace_bar(
        crate::app::AppMode::Mail,
        extensions,
        ("", tabs),
        (state.step < 14).then_some((state.step < 11, "Studio Azur")),
        search,
        Some("Demo"),
        None,
    )
    .map(|_| Tick::Ready);
    if state.step == 59 {
        let profiles = crate::ui::add_account::profile_list(
            ["alex@example.com", "team@example.org"].into_iter(),
        );
        return iced::widget::container(
            iced::widget::container(profiles.map(|_| Tick::Ready)).width(390),
        )
        .center(iced::Length::Fill)
        .into();
    }
    if state.step == 67 {
        return iced::widget::container(state.settings.view().map(|_| Tick::Ready))
            .width(720)
            .into();
    }
    if matches!(state.step, 20 | 58 | 62 | 64 | 65 | 66 | 68 | 73..=77) {
        return state.settings.view().map(|_| Tick::Ready);
    }
    if matches!(state.step, 18 | 19) {
        let toolbar = crate::ui::toolbar::toolbar(
            &state.toolbar,
            &cmdk::CommandRegistry::new(),
            &cmdk::CommandContext::default(),
            (false, &state.settings.extensions, true),
            &state.sidebar.selection,
            None,
            None,
        );
        return iced::widget::column![
            bar,
            iced::widget::container(toolbar.map(|_| Tick::Ready)).width(if state.step == 18 {
                1450.
            } else {
                610.
            }),
            state.mail.0.view().map(|_| Tick::Ready)
        ]
        .into();
    }
    let draft_ribbon = || {
        crate::ui::toolbar::compose_toolbar(
            &state.toolbar,
            &state.settings.extensions,
            state.panel.open,
            state.draft_ids[0],
            &state.composer,
        )
        .map(|_| Tick::Ready)
    };
    if reading_tab || matches!(state.step, 14..=16 | 29 | 46..=56 | 69) {
        let rail = chrome::rail(
            &state.sidebar,
            crate::app::AppMode::Mail,
            false,
            false,
            extensions,
            true,
        );
        let body = if reading_tab {
            crate::pop_out::message_view::view_message_window(
                state.draft_ids[2],
                &state.reader,
                &state.sidebar.accounts,
            )
        } else if extensions {
            crate::ui::side_panel::library::view(&state.settings, &state.library, true)
        } else {
            crate::pop_out::compose::view_compose_window(
                state.draft_ids[0],
                &state.composer,
                None,
                &state.settings.signatures,
                true,
                true,
            )
        };
        let mut workspace = iced::widget::column![bar];
        if !extensions && !reading_tab {
            workspace = workspace
                .push(draft_ribbon())
                .push(crate::ui::widgets::divider());
        }
        return workspace
            .push(iced::widget::row![
                rail.map(|_| Tick::Ready),
                body.map(|_| Tick::Ready)
            ])
            .into();
    }
    if state.step >= 11 {
        let sidebar = chrome::folders(
            state.sidebar.account_switcher().map(Message::Sidebar),
            state.sidebar.folder_content(true).map(Message::Sidebar),
            "",
        )
        .map(|_| Tick::Ready);
        let list = state.mail.0.view().map(|_| Tick::Ready);
        let registry = cmdk::CommandRegistry::new();
        let bindings = cmdk::BindingTable::new(&registry, cmdk::current_platform());
        let slide = state.panel.slide.current().map(|(_, slide)| slide);
        let plan = crate::ui::mail_layout::MailLayout::new(
            match state.step {
                30 => 1280.,
                31 => 1100.,
                33 => 1024.,
                34 => 640.,
                _ => 1500.,
            },
            true,
            state.sidebar.density.sidebar_min_width(),
            crate::ui::mail_layout::Columns {
                sidebar: if state.step == 35 {
                    220.
                } else {
                    crate::ui::layout::AZUR_SIDEBAR
                },
                list: if state.step == 35 {
                    375.
                } else {
                    crate::ui::layout::THREAD_LIST_WIDTH
                },
            },
            crate::ui::layout::SIDE_PANEL_WIDTH,
        );
        let reader = if state.step == 39 {
            crate::pop_out::compose::view_compose_window(
                state.draft_ids[0],
                &state.composer,
                None,
                &state.settings.signatures,
                true,
                true,
            )
        } else {
            state.mail.1.view_with_commands(
                &state.sidebar.accounts,
                &registry,
                &bindings,
                &cmdk::CommandContext::default(),
                plan.reader(slide.is_none()),
            )
        }
        .map(|message| match message {
            Message::ReadingPane(message) => Tick::Reader(message),
            _ => Tick::Ready,
        });
        let folders = crate::ui::motion::resize(
            sidebar,
            slide,
            state.panel.open,
            plan,
            crate::app::Divider::Sidebar,
        );
        let divider =
            crate::ui::widgets::pane_separator(crate::app::Divider::Sidebar, state.step == 12);
        let mut panes = iced::widget::row![
            crate::ui::motion::resize(
                list,
                slide,
                state.panel.open,
                plan,
                crate::app::Divider::ThreadList
            ),
            crate::ui::widgets::pane_separator(crate::app::Divider::ThreadList, state.step == 12),
            iced::widget::container(reader).width(iced::Length::Fill)
        ];
        if state.panel.open || slide.is_some() {
            let panel = crate::ui::side_panel::view(
                &state.settings.extensions,
                &state.panel,
                state.step == 39,
                None,
                jiff::civil::Weekday::Monday,
                crate::ui::side_panel::Sources {
                    calendars: Vec::new(),
                    subscriptions: &state.settings.subscriptions,
                    focus: &state.sidebar.focus,
                },
                &[],
            )
            .map(|_| Tick::Ready);
            let panel = iced::widget::row![
                crate::ui::widgets::pane_separator(crate::app::Divider::Extensions, false),
                iced::widget::container(panel).width(plan.panel - crate::app::DIVIDER_WIDTH)
            ]
            .width(plan.panel)
            .height(iced::Length::Fill)
            .into();
            panes = panes.push(crate::ui::motion::panel(panel, slide));
        }
        let workspace = if state.step == 39 {
            iced::widget::column![draft_ribbon(), crate::ui::widgets::divider(), panes]
                .width(iced::Length::Fill)
                .height(iced::Length::Fill)
                .into()
        } else {
            iced::Element::from(panes)
        };
        let panes = crate::ui::motion::workspace(
            iced::widget::row![folders, divider, workspace].into(),
            slide,
            state.panel.open,
            plan,
        );
        let panes = if state.step >= 30 {
            iced::widget::container(panes)
                .width(plan.available + 2. * crate::app::DIVIDER_WIDTH)
                .into()
        } else {
            panes
        };
        return iced::widget::column![bar, panes].into();
    }
    iced::widget::column![bar, state.editor.view(1500.).map(|_| Tick::Ready)].into()
}
