use super::*;
fn sample() -> Design {
    let mut doc = Design::default();
    doc.put("name", "Clara <Marin> & Co");
    doc.put("email", "clara@example.com");
    doc.put("url", "https://example.com/book");
    doc.put("button", "Reserve");
    doc.put("qr", "https://example.com");
    doc
}
#[test]
fn signed_ui_has_the_expected_capabilities() {
    let description: Value = serde_json::from_str(include_str!(
        "../../../../../extensions/signatures/studio.json"
    ))
    .expect("valid signature fixture");
    assert!(valid_description(&description));
    assert!(!valid_description(
        &serde_json::json!({"component":"workspace-v1"})
    ));
}
#[test]
fn layouts_have_real_text_qr_and_no_editor_attributes() {
    for layout in LAYOUTS {
        let mut doc = sample();
        doc.preset(layout);
        let html = doc.render(false, false).expect("valid signature fixture");
        assert!(html.contains("&lt;Marin&gt;"));
        assert!(!html.contains("data-azur"));
        assert!(html.contains("mailto:clara@example.com"));
        assert!(rtsk::provider::html_sanitizer::supported_template(&html));
        assert!(html.contains("data:image/png;base64,"));
        let (body, images) = crate::signature_html::extract_data_images(&html, "test");
        assert_eq!(images.len(), 1);
        assert!(body.contains("cid:"));
        assert!(doc.plain().contains("Reserve https://example.com/book"));
        assert!(
            doc.preview(true, true)
                .expect("valid signature fixture")
                .contains("data-azur")
        );
    }
}
#[test]
fn recipient_rules_are_never_sent() {
    let html = storage_html(&sample(), "@example.com").expect("valid signature fixture");
    assert!(html.starts_with("<!--courly-rule:"));
    assert!(!crate::signature_html::mail_signature(&html).contains("courly-rule"));
    assert!(valid_rule("@example.com"));
    assert!(!valid_rule("example.com"));
}
#[test]
fn team_round_trip_drops_identity_and_preserves_brand() {
    let mut doc = sample();
    doc.put("company", "Studio");
    doc.put("phone", "123");
    doc.extra.push(("Personal".into(), "not shared".into()));
    let team = files::Format::Team
        .serialize(&doc)
        .expect("valid signature fixture");
    let shared: Design = serde_json::from_str(&team).expect("valid signature fixture");
    assert_eq!(shared.get("company"), "Studio");
    for key in ["name", "email", "phone", "hand", "photo", "qr"] {
        assert_eq!(shared.get(key), "");
    }
    assert!(shared.extra.is_empty());
    assert_eq!(
        serde_json::from_str::<Design>(
            &files::Format::Courly
                .serialize(&doc)
                .expect("valid signature fixture")
        )
        .expect("valid signature fixture"),
        doc
    );
    assert!(
        files::Format::Text
            .serialize(&doc)
            .expect("valid signature fixture")
            .contains("Clara")
    );
    assert!(
        !files::Format::Html
            .serialize(&doc)
            .expect("valid signature fixture")
            .contains("data-azur")
    );
}
#[test]
fn untrusted_files_do_not_produce_active_html() {
    for (field, input) in [
        ("source", "<script>alert(1)</script>"),
        ("site", "javascript:alert(0)"),
        ("logo", "https://example.com/pixel"),
        ("font", "Arial;color:red"),
        ("accent", "#fff;"),
    ] {
        let mut doc = sample();
        doc.put(field, input);
        assert!(doc.render(false, false).is_err());
    }
}
#[test]
fn failed_save_keeps_user_changes_and_abort_does_not_close() {
    let mut editor = Editor::new(vec![], Draft::default());
    let _task = editor.change(Action::Field("name", "New".into()));
    let _task = editor.change(Action::Navigate(Next::Close));
    assert!(editor.pending.is_some());
    let _task = editor.change(Action::Saved(editor.session, Err("offline".into())));
    assert!(editor.dirty());
    assert!(editor.pending.is_none());
    let _task = editor.change(Action::Undo(false));
    assert!(!editor.dirty());
    let _task = editor.change(Action::Undo(true));
    assert!(editor.dirty());
}

#[test]
fn export_import_preserves_qr_and_plain_text() {
    let exported = files::Format::Html
        .serialize(&sample())
        .expect("export html");
    let folder = tempfile::tempdir().expect("test directory");
    let path = folder.path().join("test.html");
    std::fs::write(&path, exported).expect("fixture");
    let html = crate::signature_html::import_signature_file(&path).expect("import");
    let mut doc = Design::default();
    doc.put("source", html);
    doc.validate().expect("safe import");
    assert!(doc.plain().contains("Clara"));
    assert!(
        doc.render(false, false)
            .expect("re-export")
            .contains("data:image/png;base64,")
    );
}

#[test]
fn resizing_respects_bounds_and_is_one_undo_step() {
    let mut editor = Editor::new(vec![], Draft::default());
    let _task = editor.change(Action::Resize("banner_size", 0.5));
    let _task = editor.change(Action::Pointer(iced::Point::new(-100., 0.)));
    assert_eq!(editor.draft.design.size("banner_size"), 50);
    let _task = editor.change(Action::Pointer(iced::Point::new(-500., 0.)));
    assert_eq!(editor.draft.design.size("banner_size"), 15);
    let _task = editor.change(Action::Release);
    let _task = editor.change(Action::Undo(false));
    assert_eq!(editor.draft.design.size("banner_size"), 100);
}

#[test]
fn shared_images_are_not_stored_twice_and_rules_survive_missing_editor_data() {
    let mut doc = sample();
    doc.put(
        "photo",
        document::png(&image::DynamicImage::new_rgb8(54, 54)).expect("photo"),
    );
    let html = storage_html(&doc, "@example.com").expect("render");
    assert_eq!(
        storage_html(&doc, &existing_rule(&html)).expect("restored rule"),
        html
    );
    let packed = Stored::pack(doc.clone(), "@example.com".into(), &html);
    assert!(!packed.design.get("photo").contains("base64"));
    assert_eq!(packed.restore(&html).expect("restore").design, doc);
    let large = "a".repeat(document::LIMIT / 2);
    assert!(check_document_size(&serde_json::json!([large, large])).is_err());
}

#[test]
fn sync_refresh_preserves_the_active_mailbox_and_never_replaces_unsaved_edits() {
    let saved = Draft {
        account: "one".into(),
        id: Some("selected".into()),
        name: "Old".into(),
        ..Draft::default()
    };
    let mut editor = Editor::new(vec![], saved.clone());
    let other = Draft {
        account: "other".into(),
        name: "Other".into(),
        ..saved.clone()
    };
    let changed = Draft {
        name: "Updated".into(),
        ..saved.clone()
    };
    editor.refresh = Some(2);
    let _ = editor.change(Action::Refreshed(1, Ok(vec![other.clone()])));
    assert_eq!(editor.draft, saved);
    let _ = editor.change(Action::Refreshed(2, Ok(vec![other, changed.clone()])));
    assert_eq!(editor.draft, changed);
    assert!(!editor.dirty());
    editor.refresh = Some(3);
    editor.draft.name = "Editing".into();
    let _ = editor.change(Action::Refreshed(3, Ok(vec![saved])));
    assert_eq!(editor.draft.name, "Editing");
    assert!(editor.dirty());
}

#[test]
fn team_templates_pick_up_only_the_destination_identity() {
    for source in [
        include_str!("../../../examples/signature-templates/Horizon.courlyteam"),
        include_str!("../../../examples/signature-templates/Folio.courlyteam"),
        include_str!("../../../examples/signature-templates/Linea.courlyteam"),
    ] {
        let template: Design = serde_json::from_str(source).expect("team file");
        let mut design = template.team().expect("safe team fields");
        assert_eq!(template, design);
        design.validate().expect("valid sizes and media");
        assert!(design.plain().trim().is_empty());
        design.put("name", "Taylor Hill");
        design.put("email", "taylor@example.com");
        for (dark, mobile) in [(false, false), (true, true)] {
            let html = design.render(dark, mobile).expect("render");
            assert!(html.contains("Taylor Hill"));
            assert!(html.contains("mailto:taylor@example.com"));
            assert!(rtsk::provider::html_sanitizer::supported_template(&html));
        }
        let exported = files::Format::Team.serialize(&design).expect("export");
        assert_eq!(
            serde_json::from_str::<Design>(&exported).expect("reload"),
            template
        );
    }
}
