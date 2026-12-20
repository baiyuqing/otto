//! Key names accepted by `parse_key` and the open/toggle conflict rules of
//! `Bindings::parse`.
use super::*;

const COMPOSER_CONFLICT: &str = "ui.observer open/toggle must not override typing, submission, paste or composer controls; use F6 or modified arrows/letters";

#[test]
fn named_keys_parse_to_their_key_codes() {
    for (name, code) in [
        ("Alt+Up", KeyCode::Up),
        ("Alt+Down", KeyCode::Down),
        ("Alt+Home", KeyCode::Home),
        ("Alt+PgUp", KeyCode::PageUp),
        ("Alt+PageUp", KeyCode::PageUp),
        ("Alt+PgDn", KeyCode::PageDown),
        ("Alt+PageDown", KeyCode::PageDown),
        ("Alt+Tab", KeyCode::Tab),
        ("Alt+Enter", KeyCode::Enter),
    ] {
        assert_eq!(
            parse_key(name),
            Ok(Some(KeyEvent::new(code, KeyModifiers::ALT))),
            "{name}"
        );
    }
}

/// A key name of several characters that is not a named key or F1-F12 is
/// rejected, not read as its first letter.
#[test]
fn an_unknown_multi_character_key_name_is_rejected() {
    assert_eq!(
        parse_key("Alt+xyz"),
        Err("Invalid ui.observer key 'Alt+xyz'; use e.g. F6, Ctrl+Left, Alt+o, or Esc".into())
    );
    assert_eq!(
        Bindings::parse(&ObserverBindings {
            toggle: "Alt+xyz".into(),
            ..ObserverBindings::default()
        })
        .unwrap_err(),
        "Invalid ui.observer key 'Alt+xyz'; use e.g. F6, Ctrl+Left, Alt+o, or Esc"
    );
}

/// Each composer conflict rule rejects a toggle or open key on its own:
/// modified Enter/Tab/Esc, Shift+letter, the Ctrl letters the composer uses,
/// and any unmodified key other than a function key.
#[test]
fn every_composer_conflict_rule_rejects_an_open_or_toggle_key() {
    for key in [
        "Alt+Enter",
        "Shift+Tab",
        "Alt+Esc",
        "Shift+x",
        "Ctrl+a",
        "Ctrl+O",
        "Ctrl+v",
        "Left",
        "Home",
        "PgDn",
    ] {
        for action in ["toggle", "open"] {
            let mut config = ObserverBindings::default();
            match action {
                "toggle" => config.toggle = key.into(),
                _ => {
                    config.toggle = String::new();
                    config.open = key.into();
                }
            }
            assert_eq!(
                Bindings::parse(&config).unwrap_err(),
                COMPOSER_CONFLICT,
                "{action}: {key}"
            );
        }
    }
}

#[test]
fn modified_arrows_letters_and_function_keys_remain_legal_toggles() {
    for (name, key) in [
        ("Alt+Up", KeyEvent::new(KeyCode::Up, KeyModifiers::ALT)),
        (
            "Ctrl+Left",
            KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL),
        ),
        (
            "Alt+o",
            KeyEvent::new(KeyCode::Char('o'), KeyModifiers::ALT),
        ),
        (
            "Ctrl+b",
            KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL),
        ),
        ("F9", KeyEvent::new(KeyCode::F(9), KeyModifiers::NONE)),
    ] {
        let bindings = Bindings::parse(&ObserverBindings {
            toggle: name.into(),
            ..ObserverBindings::default()
        })
        .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(bindings.toggle(key), "{name}");
    }
}
