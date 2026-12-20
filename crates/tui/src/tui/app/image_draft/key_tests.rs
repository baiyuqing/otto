//! Image draft keys and submission, as listed under "Image input" in
//! docs/manual/interactive-use.md: up to four images, `Alt+1` through `Alt+4`
//! remove a numbered image, `Backspace` at the start of the text removes the
//! last one, and images are sent only in a new turn.
use super::*;
use base64::Engine as _;

fn app() -> (App, Remote) {
    let remote = Remote::offline(Vec::new());
    let app = App::new(&Backend::Attach(&remote));
    (app, remote)
}

/// A 1x1 synthetic PNG whose single gray value tells the images apart.
fn png(shade: u8) -> Block {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageLuma8(image::GrayImage::from_pixel(1, 1, image::Luma([shade])))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    Block::image(
        base64::engine::general_purpose::STANDARD.encode(bytes.into_inner()),
        "image/png",
    )
}

fn draft(shades: &[u8]) -> Vec<Block> {
    shades.iter().map(|shade| png(*shade)).collect()
}

fn key(app: &mut App, remote: &Remote, code: KeyCode, modifiers: KeyModifiers) -> bool {
    app.image_draft_key(KeyEvent::new(code, modifiers), &Backend::Attach(remote))
}

fn last_system(app: &App) -> Option<&str> {
    app.entries
        .iter()
        .rev()
        .find(|entry| entry.kind == Some(EntryKind::System))
        .map(|entry| entry.raw.as_str())
}

#[test]
fn alt_digits_remove_the_numbered_image() {
    let (mut app, remote) = app();
    for (digit, before, after) in [
        ('1', &[1, 2][..], &[2][..]),
        ('2', &[1, 2, 3], &[1, 3]),
        ('3', &[1, 2, 3], &[1, 2]),
        ('4', &[1, 2, 3, 4], &[1, 2, 3]),
    ] {
        app.draft_images = draft(before);
        assert!(key(
            &mut app,
            &remote,
            KeyCode::Char(digit),
            KeyModifiers::ALT
        ));
        assert!(
            app.draft_images == draft(after),
            "Alt+{digit} on {before:?}"
        );
    }
}

#[test]
fn an_alt_digit_past_the_last_image_removes_nothing() {
    let (mut app, remote) = app();
    app.draft_images = draft(&[1, 2]);
    assert!(key(
        &mut app,
        &remote,
        KeyCode::Char('3'),
        KeyModifiers::ALT
    ));
    assert!(app.draft_images == draft(&[1, 2]));
}

#[test]
fn alt_digits_are_not_image_keys_without_images() {
    let (mut app, remote) = app();
    for digit in ['1', '4'] {
        assert!(!key(
            &mut app,
            &remote,
            KeyCode::Char(digit),
            KeyModifiers::ALT
        ));
    }
    assert!(app.draft_images.is_empty());
}

#[test]
fn backspace_removes_the_last_image_only_at_the_start_of_the_text() {
    let (mut app, remote) = app();
    app.composer.set_input("ab");
    app.draft_images = draft(&[1, 2]);
    assert!(!key(
        &mut app,
        &remote,
        KeyCode::Backspace,
        KeyModifiers::NONE
    ));
    assert!(app.draft_images == draft(&[1, 2]));
    app.composer.cursor = 0;
    assert!(key(
        &mut app,
        &remote,
        KeyCode::Backspace,
        KeyModifiers::NONE
    ));
    assert!(app.draft_images == draft(&[1]));
    app.draft_images.clear();
    assert!(!key(
        &mut app,
        &remote,
        KeyCode::Backspace,
        KeyModifiers::NONE
    ));
}

/// With four images attached the clipboard key reports the limit without
/// reading the pasteboard: the limit is checked before the image is loaded.
#[cfg(target_os = "macos")]
#[test]
fn clipboard_keys_report_the_four_image_limit() {
    let (mut app, remote) = app();
    for (code, modifiers) in [
        (KeyCode::F(8), KeyModifiers::NONE),
        (KeyCode::Char('v'), KeyModifiers::CONTROL),
    ] {
        app.entries.clear();
        app.draft_images = draft(&[1, 2, 3, 4]);
        assert!(key(&mut app, &remote, code, modifiers), "{code:?}");
        assert!(app.draft_images == draft(&[1, 2, 3, 4]));
        assert_eq!(
            last_system(&app),
            Some("Up to four images per prompt. Press F9 to remove the last one.")
        );
    }
}

/// The clipboard keys are documented for macOS only.
#[cfg(not(target_os = "macos"))]
#[test]
fn clipboard_keys_are_not_image_keys_on_other_systems() {
    let (mut app, remote) = app();
    assert!(!key(&mut app, &remote, KeyCode::F(8), KeyModifiers::NONE));
    assert!(!key(
        &mut app,
        &remote,
        KeyCode::Char('v'),
        KeyModifiers::CONTROL
    ));
    assert!(app.entries.is_empty());
}

#[test]
fn a_disconnected_session_keeps_the_image_draft() {
    let (mut app, _remote) = app();
    app.draft_images = draft(&[1]);
    app.connected = false;
    assert_eq!(app.submit_image_draft(), None);
    assert!(app.draft_images == draft(&[1]));
    assert_eq!(
        last_system(&app),
        Some("Images can only be sent in a new turn. Draft retained; retry when Otto is idle.")
    );
    app.connected = true;
    assert_eq!(app.submit_image_draft(), Some(Action::ImagePrompt));
}
