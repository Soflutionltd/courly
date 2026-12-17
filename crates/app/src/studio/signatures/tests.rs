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
fn postal_address_is_editable_without_changing_the_mail_fragment() {
    assert_eq!(text_section("address"), "identity");
    assert_eq!(text_section("note"), "note");
    let mut design = sample();
    design.put("address", "12 Example Street");
    let index = document::TARGETS
        .iter()
        .position(|key| *key == "address")
        .expect("address target");
    let preview = design.preview(false, false).expect("preview");
    assert!(preview.contains(&format!(
        r#"<span data-azur="{index}">12 Example Street</span>"#
    )));
    let body = design.render(false, false).expect("message");
    assert!(body.contains("<br>12 Example Street"));
    assert!(!body.contains("data-azur"));
}

#[test]
fn editable_sign_off_round_trips_and_does_not_duplicate_in_html() {
    let mut editor = Editor::new(
        vec![],
        Draft {
            design: sample(),
            ..Draft::default()
        },
    );
    let before = storage_html(&editor.draft.design, "").expect("message");
    assert!(editor.opening.is_empty());
    let _task = editor.change(Action::Edit(Some("name")));
    let updated = "Merci <équipe> & amis,\nÀ bientôt";
    let _task = editor.change(Action::Opening(text_editor::Action::Edit(
        text_editor::Edit::Paste(Arc::new(updated.into())),
    )));
    assert!(editor.editing.is_none());
    let _task = editor.change(Action::Mobile(true));
    assert_eq!(editor.opening.text(), updated);
    let design = editor.draft.design.clone();
    let mail = storage_html(&design, "").expect("message");
    assert!(mail.contains("Merci &lt;équipe&gt; &amp; amis,<br>À bientôt"));
    assert!(mail.find("Merci").expect("opening") < mail.find("Clara").expect("identity"));
    assert!(design.plain().starts_with(updated));
    assert!(
        !design
            .preview(false, false)
            .expect("preview")
            .contains("Merci")
    );
    assert!(editor.dirty());
    let restored = Stored::pack(design.clone(), String::new(), &mail)
        .restore(&mail)
        .expect("stored design");
    assert_eq!(restored.design, design);
    let _task = editor.change(Action::ConvertHtml);
    assert!(editor.opening.is_empty());
    assert_eq!(
        editor
            .draft
            .design
            .render(false, false)
            .expect("converted HTML")
            .matches("Merci")
            .count(),
        1
    );
    let _task = editor.change(Action::Undo(false));
    assert_eq!(editor.opening.text(), updated);
    let _task = editor.change(Action::Opening(text_editor::Action::SelectAll));
    let _task = editor.change(Action::Opening(text_editor::Action::Edit(
        text_editor::Edit::Backspace,
    )));
    assert_eq!(
        storage_html(&editor.draft.design, "").expect("original HTML"),
        before
    );
    assert!(!editor.dirty());
    editor.replace(Draft {
        design: restored.design,
        ..Draft::default()
    });
    assert_eq!(editor.opening.text(), updated);
    editor.replace(Draft::default());
    assert!(editor.opening.is_empty());
}

#[test]
fn a_text_only_signature_is_valid_and_rejects_oversized_pastes() {
    let mut editor = Editor::new(vec![], Draft::default());
    for text in [
        "Best wishes".to_string(),
        "a".repeat(document::FIELD_LIMIT + 1),
    ] {
        let _task = editor.change(Action::Opening(text_editor::Action::Edit(
            text_editor::Edit::Paste(Arc::new(text)),
        )));
    }
    assert_eq!(editor.opening.text(), "Best wishes");
    assert!(editor.draft.design.check_ready().is_ok());
    assert_eq!(
        files::Format::Text
            .serialize(&editor.draft.design)
            .expect("plain text"),
        "Best wishes"
    );
    assert!(
        files::Format::Html
            .serialize(&editor.draft.design)
            .expect("export HTML")
            .contains("Best wishes")
    );
    assert!(!editor.notice.is_empty());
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

#[test]
fn network_logos_are_linked_embedded_and_validated() {
    let mut doc = Design::default();
    for network in social::NETWORKS {
        doc.put(network.key, "https://example.com/a?one=1&two=2");
    }
    let html = doc.render(false, false).expect("all brands render");
    let (body, images) = crate::signature_html::extract_data_images(&html, "test");
    assert_eq!(images.len(), social::NETWORKS.len());
    assert!(body.contains("alt=\"Instagram\""));
    assert!(body.contains("one=1&amp;two=2"));
    assert!(doc.plain().contains("one=1&two=2"));
    assert!(!html.contains("<svg"));
    assert!(rtsk::provider::html_sanitizer::supported_template(&html));
    for n in social::NETWORKS {
        let mut bad = doc.clone();
        bad.put(n.key, "javascript:void(0)");
        assert!(bad.render(false, false).is_err());
    }
    let shared = doc.team().expect("team");
    assert!(
        social::NETWORKS
            .iter()
            .all(|n| shared.get(n.key).is_empty())
    );
}

#[test]
fn brand_colors_shapes_undo_and_legacy_links() {
    let account = Account {
        id: "a".into(),
        email: "a@example.com".into(),
        name: "A".into(),
    };
    let mut editor = Editor::new(vec![account.clone()], Draft::new(&account));
    let _task = editor.change(Action::Field(
        "linkedin",
        "https://example.com/profile".into(),
    ));
    let initial = editor.draft.design.render(false, false).expect("logo");
    let _task = editor.change(Action::Field("social_mode", "black".into()));
    let black = editor.draft.design.render(false, false).expect("black");
    assert_ne!(black, initial);
    let _task = editor.change(Action::Field("shape", "plain".into()));
    assert_ne!(
        black,
        editor.draft.design.render(false, false).expect("shape")
    );
    let _task = editor.change(Action::RemoveNetwork("linkedin"));
    assert!(
        !editor
            .draft
            .design
            .render(false, false)
            .expect("no link")
            .contains("profile")
    );
    let _task = editor.change(Action::Undo(false));
    assert_eq!(
        editor.draft.design.get("linkedin"),
        "https://example.com/profile"
    );
    editor.draft.design.fields.remove("social_mode");
    assert!(
        editor
            .draft
            .design
            .render(false, false)
            .expect("legacy")
            .contains(">LinkedIn</a>")
    );
}

#[test]
fn folder_and_routing_are_private_and_destinations_are_distinct() {
    let mut doc = sample();
    doc.put("folder", "Internal projects");
    doc.put(
        "banner",
        document::png(&image::DynamicImage::new_rgba8(8, 8)).expect("fixture"),
    );
    doc.fields.remove("banner_url");
    assert_eq!(doc.banner_url(), doc.get("url"));
    doc.put("banner_url", "https://example.com/gallery");
    doc.put("note", "First line\nSecond line");
    doc.put("eco", "Save paper <please>");
    let html = storage_html(&doc, "@example.com").expect("storage");
    let visible = crate::signature_html::mail_signature(&html);
    assert!(visible.contains("https://example.com/book"));
    assert!(visible.contains("https://example.com/gallery"));
    assert!(visible.contains("First line<br>Second line"));
    assert!(visible.contains("Save paper &lt;please&gt;"));
    assert!(!visible.contains("Internal projects"));
    assert!(!doc.plain().contains("Internal projects"));
    assert_eq!(doc.team().expect("team").get("folder"), "");
    let restored = Stored::pack(doc.clone(), "@example.com".into(), &html)
        .restore(&html)
        .expect("round trip");
    assert_eq!(restored.design, doc);
    doc.put("banner_url", "file:///etc/hidden");
    assert!(doc.validate().is_err());
}

#[test]
fn incomplete_links_are_editable_but_not_ready_for_a_message() {
    let mut doc = sample();
    doc.put("instagram", "");
    assert!(doc.preview(false, false).is_ok());
    assert!(doc.check_ready().is_err());
    assert!(files::Format::Html.serialize(&doc).is_err());
    doc.put("instagram", "https://example.com/profile");
    assert!(doc.check_ready().is_ok());
    let mut imported = Design::default();
    imported.put("source", r#"<img src="https://example.com/logo.png">"#);
    assert!(imported.check_ready().is_ok());
}

#[test]
fn html_conversion_preserves_unfinished_links() {
    for missing in ["url", "instagram"] {
        let mut design = sample();
        design.put("button", "Book");
        design.put(missing, "");
        let mut editor = Editor::new(
            vec![],
            Draft {
                design: design.clone(),
                ..Draft::default()
            },
        );
        let _task = editor.change(Action::ConvertHtml);
        assert_eq!(editor.draft.design, design);
        assert!(!editor.notice.is_empty());
        assert!(editor.html.text().is_empty());
    }
}

#[test]
fn edit_html_then_undo_restores_the_original_blocks() {
    let mut editor = Editor::new(
        vec![],
        Draft {
            design: sample(),
            ..Draft::default()
        },
    );
    editor.draft.design.put("folder", "Work");
    let original = editor.draft.design.clone();
    let _task = editor.change(Action::ConvertHtml);
    assert!(editor.html.text().contains("Clara"));
    assert_eq!(editor.draft.design.get("name"), "");
    assert_eq!(editor.draft.design.get("folder"), "Work");
    let _task = editor.change(Action::Html(text_editor::Action::Edit(
        text_editor::Edit::Paste(Arc::new("<script>bad()</script>".into())),
    )));
    assert!(editor.draft.design.render(false, false).is_err());
    let _task = editor.change(Action::Undo(false));
    assert!(editor.draft.design.render(false, false).is_ok());
    let _task = editor.change(Action::Undo(false));
    assert_eq!(editor.draft.design, original);
    assert!(editor.html.text().is_empty());
}

#[test]
fn settings_open_the_requested_signature_and_can_create_a_new_one() {
    let account = Account {
        id: "work".into(),
        email: "work@example.com".into(),
        name: "Work".into(),
    };
    let mut editor = Editor::new(vec![account.clone()], Draft::new(&account));
    let mut alpha = Draft::new(&account);
    alpha.id = Some("first".into());
    alpha.new_mail = true;
    let mut beta = Draft::new(&account);
    beta.id = Some("second".into());
    editor.requested_id = beta.id.clone();
    let _task = editor.change(Action::Loaded(
        editor.session,
        Ok(vec![alpha, beta.clone()]),
    ));
    assert_eq!(editor.draft.id, beta.id);
    editor.create_on_load = true;
    let _task = editor.change(Action::Loaded(editor.session, Ok(vec![beta])));
    assert!(editor.draft.id.is_none());
    assert_eq!(editor.draft.account, "work");
}

#[test]
fn the_collection_preserves_content_and_can_be_undone_in_one_step() {
    assert!(catalog::COLLECTION.len() >= 15);
    let mut names = std::collections::BTreeSet::new();
    let mut designs = std::collections::BTreeSet::new();
    let mut design = sample();
    design.put("name", "Taylor Hill");
    design.put("opening", "Best wishes,");
    design.put("folder", "Work");
    design.put("instagram", "https://example.com/photos");
    design.put("company", "Example");
    design.put("address", "12 Example Street");
    design.put("legal", "Private");
    let draft = Draft {
        account: "work".into(),
        rule: "@example.com".into(),
        new_mail: true,
        design,
        ..Draft::default()
    };
    let mut editor = Editor::new(vec![], draft.clone());
    for (index, template) in catalog::COLLECTION.iter().enumerate() {
        assert!(names.insert(template.name));
        let example = template.sample();
        example.check_ready().expect("ready sample");
        let preview = example.render(false, false).expect("sample markup");
        assert!(rtsk::provider::html_sanitizer::supported_template(&preview));
        let mut blank = Design::default();
        template.apply(&mut blank);
        assert!(blank.plain().is_empty());
        assert!(blank.check_ready().is_err());
        let _task = editor.change(Action::Template(index));
        let styled = &editor.draft.design;
        assert_eq!(styled.get("collection"), template.name);
        assert_eq!(styled.get("folder"), "Work");
        assert_eq!(styled.plain(), draft.design.plain());
        assert_eq!(editor.draft.account, draft.account);
        assert_eq!(editor.draft.rule, draft.rule);
        assert!(editor.draft.new_mail);
        assert_eq!(editor.opening.text(), "Best wishes,");
        let body = styled.render(false, false).expect("render");
        assert!(
            rtsk::provider::html_sanitizer::supported_template(&body),
            "{}",
            template.name
        );
        assert!(body.contains("Taylor Hill"));
        assert!(!body.contains("Clara Marin"));
        assert!(!body.contains("data-azur"));
        assert!(designs.insert(body.clone()));
        let restored = Stored::pack(styled.clone(), String::new(), &body)
            .restore(&body)
            .expect("reopen");
        assert_eq!(&restored.design, styled);
        let team = styled.team().expect("team");
        assert_eq!(team.get("collection"), template.name);
        assert_eq!(team.get("email"), "");
        for dark in [true, false] {
            let preview = styled.preview(dark, true).expect("mobile");
            assert!(preview.contains("data-azur"));
        }
        let _task = editor.change(Action::Undo(false));
        assert_eq!(editor.draft, draft);
    }
}

#[test]
fn template_initials_are_escaped_and_yield_to_real_images() {
    let mut design = sample();
    design.put("name", "<smith &co");
    design.put("qr", "");
    for template in catalog::COLLECTION {
        template.apply(&mut design);
        let body = design.render(false, false).expect("safe initials");
        assert!(!body.contains("<&"));
        if template.name == "Studio" {
            assert!(body.contains("&lt;&amp;"));
            let mut portrait = design.clone();
            portrait.put(
                "photo",
                document::png(&image::DynamicImage::new_rgb8(48, 48)).expect("image"),
            );
            let mail = portrait.render(false, false).expect("photo");
            assert!(mail.contains("data:image/png"));
            assert!(!mail.contains("&lt;&amp;"));
        }
        design.preset("professional");
        assert!(design.get("collection").is_empty());
    }
}

#[test]
fn inline_typing_preserves_the_template_and_uses_the_rendered_glyphs() {
    use iced::{Point, advanced::mouse::click::Kind};
    use text_editor::{Action as Input, Edit};

    let mut design = sample();
    design.put("name", "Éva Marin");
    design.put("qr", "");
    for (index, template) in catalog::COLLECTION.iter().enumerate() {
        template.apply(&mut design);
        design.put("italic", "yes");
        design.put("underline", "yes");
        let mut editor = Editor::new(
            vec![],
            Draft {
                design: design.clone(),
                ..Default::default()
            },
        );
        let mobile = index % 2 == 1;
        let zoom = if mobile { 0.8 } else { 1.2 };
        let html = design.preview(mobile, mobile).expect("signature");
        let page = surface::paint_document(&html, if mobile { 318. } else { 580. }, zoom, true);
        let area = page.areas.iter().find(|(id, _)| *id == 0).expect("name").1;
        let line = page
            .text
            .iter()
            .find(|line| line.text.contains("Éva"))
            .expect("name line");
        let first = &line.cells[0];
        let point = Point::new(
            first.x + first.width * 0.9 - area.x,
            line.y + line.height * 0.5 - area.y,
        );
        editor.preview = Some(Arc::new(page));
        let _task = editor.change(Action::Inline("name", Input::Click(point, Kind::Single)));
        assert_eq!(
            editor.inline.cursor().position.index,
            "É".len(),
            "{}",
            template.name
        );
        assert!(!editor.dirty());
        assert_eq!(
            editor
                .draft
                .design
                .clone()
                .preview_field(mobile, mobile, editor.editing)
                .expect("focused"),
            html
        );
        let _task = editor.change(Action::Inline(
            "name",
            Input::Drag(Point::new(area.width, area.height)),
        ));
        assert_eq!(editor.inline.selection().as_deref(), Some("va Marin"));
        assert!(
            editor
                .inline_marks("name")
                .iter()
                .any(|(rect, selected)| *selected && rect.width > 10.)
        );
        let _task = editor.change(Action::Inline("name", Input::Edit(Edit::Insert('l'))));
        let mut expected = design.clone();
        expected.put("name", "Él");
        assert_eq!(editor.draft.design, expected);
        let _task = editor.change(Action::Inline("name", Input::Edit(Edit::Enter)));
        assert!(editor.editing.is_none());
    }
}

#[test]
fn inline_clear_keeps_a_caret_without_sending_a_spacer_or_exposing_a_link_prefix() {
    use text_editor::{Action as Input, Edit};
    let mut design = sample();
    design.put("site", "https://example.com");
    let mut editor = Editor::new(
        vec![],
        Draft {
            design,
            ..Default::default()
        },
    );
    for key in ["name", "email", "site", "button"] {
        let _task = editor.change(Action::Edit(Some(key)));
        if key == "site" {
            assert_eq!(editor.inline.text(), "example.com");
        }
        let _task = editor.change(Action::Inline(key, Input::SelectAll));
        let _task = editor.change(Action::Inline(key, Input::Edit(Edit::Backspace)));
        assert_eq!(editor.draft.design.get(key), "");
        let html = editor
            .draft
            .design
            .clone()
            .preview_field(false, false, editor.editing)
            .expect("empty line");
        editor.preview = Some(Arc::new(surface::paint_document(&html, 580., 1., true)));
        assert_eq!(editor.inline_marks(key).len(), 1, "{key}");
        assert!(
            !editor
                .draft
                .design
                .render(false, false)
                .expect("mail")
                .contains('\u{a0}')
        );
        let _task = editor.change(Action::Inline(
            key,
            Input::Edit(Edit::Paste(Arc::new("example.org".into()))),
        ));
        assert_eq!(
            editor.draft.design.get(key),
            if key == "site" {
                "https://example.org"
            } else {
                "example.org"
            }
        );
    }
}

#[test]
fn inline_website_cannot_acquire_a_second_scheme() {
    use text_editor::{Action as Input, Edit};
    let mut editor = Editor::new(
        vec![],
        Draft {
            design: sample(),
            ..Default::default()
        },
    );
    let _task = editor.change(Action::Edit(Some("site")));
    for ch in "https://example.org".chars() {
        let _task = editor.change(Action::Inline("site", Input::Edit(Edit::Insert(ch))));
    }
    assert_eq!(editor.draft.design.get("site"), "https://example.org");
    assert_eq!(editor.inline.text(), "example.org");
    let first = editor.inline_frame.expect("first preview");
    assert_ne!(first, editor.render);
    let _task = editor.change(Action::Rendered(first, Err(invalid())));
    assert_eq!(editor.inline_frame, Some(editor.render));
    for url in ["http://example.com", "https://https://example.com"] {
        let _task = editor.change(Action::Inline("site", Input::SelectAll));
        let _task = editor.change(Action::Inline(
            "site",
            Input::Edit(Edit::Paste(Arc::new(url.into()))),
        ));
        assert_eq!(editor.draft.design.get("site"), "https://example.org");
        assert_eq!(editor.inline.text(), "example.org");
        assert!(!editor.notice.is_empty());
    }
}

#[test]
fn imported_media_is_visible_in_a_signature_with_only_a_sign_off() {
    let folder = tempfile::tempdir().expect("test directory");
    let path = folder.path().join("graphic.png");
    image::RgbaImage::from_pixel(1200, 480, image::Rgba([25, 117, 184, 255]))
        .save(&path)
        .expect("fixture");
    for key in ["logo", "photo", "banner", "hand"] {
        let mut editor = Editor::new(vec![], Draft::default());
        editor.draft.design.put("opening", "===\n==");
        editor.right = false;
        editor.busy = true;
        let previous = editor.render;
        let graphic = files::photo(&path, key).expect("read image");
        let asset = editor
            .media_target(key)
            .prepare(graphic.clone())
            .expect("media");
        let _task = editor.change(Action::File(editor.session, Ok(Some(asset))));
        let _stale = editor.change(Action::Rendered(previous, Err(invalid())));
        assert!(editor.error.is_empty());
        assert_eq!(editor.section, key);
        assert!(editor.right && !editor.busy);
        let design = &editor.draft.design;
        let page = editor
            .preview
            .as_ref()
            .expect("preview installed with the file");
        let (iced::advanced::image::Handle::Rgba { pixels, .. }, _) = &page.tiles[0] else {
            panic!("no pixels")
        };
        assert!(
            pixels.as_chunks::<4>().0.contains(&[25, 117, 184, 255]),
            "no image pixels for {key}"
        );
        assert!(
            page.areas
                .iter()
                .any(|(id, area)| document::TARGETS.get(*id) == Some(&key)
                    && area.width > 30.
                    && area.height > 8.
                    && area.y + area.height <= page.height + 1.),
            "missing {key}"
        );
        assert!(
            design
                .render(false, false)
                .expect("mail")
                .contains(&graphic)
        );
    }
}
#[test]
fn gallery_renders_all_previews() {
    let mut editor = Editor::new(vec![], Draft::default());
    editor.right = false;
    editor.compact_left = true;
    let _task = editor.change(Action::Tab(3));
    assert!(editor.right && !editor.compact_left && editor.loading_gallery);
    for index in 0..catalog::COLLECTION.len() {
        let page = catalog::preview(index).expect("preview");
        let _task = editor.change(Action::Gallery(editor.session, Ok(page)));
        assert_eq!(editor.gallery.len(), index + 1);
    }
    assert!(!editor.loading_gallery);
    let _task = editor.change(Action::Tab(0));
    let _task = editor.change(Action::Tab(3));
    assert!(!editor.loading_gallery);
}
