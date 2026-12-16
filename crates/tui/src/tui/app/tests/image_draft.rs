use super::*;
use crossterm::event::KeyModifiers;
use otto_core::model::Block;

#[test]
fn path_recognition_is_literal_and_counts_characters() {
    for path in ["'/tmp/a b.PNG' ", "\"/tmp/a b.PNG\"", "/tmp/a\\ b.PNG "] {
        assert_eq!(
            super::super::image_draft::dropped_path(&format!("猫 {path}")),
            Some((2, "/tmp/a b.PNG".into()))
        );
    }
    for text in [
        "https://example.invalid/photo.png",
        "relative.jpg",
        "[Image #1]",
        "/tmp/a.png; echo hello",
        "/tmp/a.pdf",
    ] {
        assert!(super::super::image_draft::dropped_path(text).is_none());
    }
}

#[test]
fn only_a_confirmed_drop_reads_an_image_and_preserves_surrounding_text() {
    let (mut app, remote) = app();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .unwrap();
    let dir = tempfile::tempdir_in(root).unwrap();
    let file = dir.path().join("my image.png");
    app.composer.set_input("看 后面");
    app.composer.cursor = 2;
    app.insert_text(&format!("'{}' ", file.display()));
    let pasted = app.composer.input.clone();
    assert!(app.draft_images.is_empty());
    assert!(app.composer_notice_lines()[0].contains("F10"));
    press(&mut app, &remote, KeyCode::F(10));
    assert_eq!(app.composer.input, pasted);
    assert!(app.draft_images.is_empty());
    image::RgbImage::new(2, 2).save(&file).unwrap();
    press(&mut app, &remote, KeyCode::F(10));
    assert_eq!(app.composer.input.iter().collect::<String>(), "看 后面");
    assert_eq!(app.composer.cursor, 2);
    assert_eq!(app.draft_images.len(), 1);
    app.draft_images[0].validate().unwrap();
    app.composer
        .set_input(&format!("/attach-image {}", file.display()));
    press(&mut app, &remote, KeyCode::Enter);
    assert_eq!(app.draft_images.len(), 2);
    assert!(app.composer.input.is_empty());
    assert_eq!(
        app.handle_key(
            enter(),
            &Backend::Attach(&remote),
            &CancellationToken::new()
        ),
        Some(Action::ImagePrompt)
    );
}

#[test]
fn image_keys_edit_only_the_selected_attachments() {
    let (mut app, remote) = app();
    app.composer.set_input("[Image #1]");
    app.draft_images = ["a", "b", "c", "d"]
        .map(|id| Block::image(id, "image/png"))
        .to_vec();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::ALT),
        &Backend::Attach(&remote),
        &CancellationToken::new(),
    );
    assert_eq!(
        app.draft_images
            .iter()
            .map(|b| b.data.as_str())
            .collect::<Vec<_>>(),
        ["a", "c", "d"]
    );
    press(&mut app, &remote, KeyCode::F(9));
    press(&mut app, &remote, KeyCode::Home);
    press(&mut app, &remote, KeyCode::Backspace);
    assert_eq!(app.draft_images.len(), 1);
    assert_eq!(app.draft_images[0].data, "a");
    assert_eq!(app.composer.input.iter().collect::<String>(), "[Image #1]");
}
