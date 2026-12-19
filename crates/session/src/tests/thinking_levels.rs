//! The recorded reasoning effort: `Store::update_thinking_level`,
//! `Store::record_thinking_level` and the `thinking_level_change` records
//! they write. The empty level is the unrecorded default and is written as
//! Pi level `off`.

use super::*;

const LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// The `thinkingLevel` of every `thinking_level_change` record, in order.
fn recorded_levels(path: &str) -> Vec<String> {
    json_lines(Path::new(path))
        .iter()
        .filter(|line| line["type"] == "thinking_level_change")
        .map(|line| line["thinkingLevel"].as_str().expect("level").to_owned())
        .collect()
}

fn reopened_level(path: &str) -> Option<String> {
    let (store, _) = Store::open(path).expect("open");
    let level = store.recorded_thinking_level();
    store.close().expect("close");
    level
}

#[test]
fn every_level_is_written_and_read_back_after_reopen() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let path = store.path();
    assert_eq!(store.recorded_thinking_level(), None);
    for level in LEVELS {
        store.update_thinking_level(level).expect(level);
        assert_eq!(store.recorded_thinking_level().as_deref(), Some(level));
    }
    store.close().expect("close");
    assert_eq!(recorded_levels(&path), LEVELS);
    for level in LEVELS {
        let (store, _) = Store::open(&path).expect("open");
        store.update_thinking_level(level).expect(level);
        store.close().expect("close");
        assert_eq!(reopened_level(&path).as_deref(), Some(level));
    }
}

#[test]
fn update_writes_only_a_change_and_writes_the_default_as_off() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let path = store.path();
    store.update_thinking_level("").expect("default level");
    assert_eq!(store.recorded_thinking_level(), None);
    assert!(recorded_levels(&path).is_empty());

    store.update_thinking_level("high").expect("high");
    store.update_thinking_level("high").expect("unchanged");
    assert_eq!(recorded_levels(&path), ["high"]);
    store
        .update_thinking_level("")
        .expect("back to the default");
    assert_eq!(recorded_levels(&path), ["high", "off"]);
    assert_eq!(store.recorded_thinking_level().as_deref(), Some(""));
    store.close().expect("close");
    assert_eq!(reopened_level(&path).as_deref(), Some(""));
}

#[test]
fn an_unknown_level_is_rejected_without_writing() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let before = fs::read(store.path()).expect("read");
    for result in [
        store.update_thinking_level("off"),
        store.update_thinking_level("bogus"),
        store.record_thinking_level("bogus"),
    ] {
        let error = result.expect_err("unknown level");
        assert_eq!(error.kind(), PiErrorKind::Invalid);
        assert!(
            error
                .to_string()
                .contains("invalid thinking: must be one of low, medium, high, xhigh, max"),
            "{error}"
        );
    }
    assert_eq!(fs::read(store.path()).expect("read"), before);
    assert_eq!(store.recorded_thinking_level(), None);
    store.close().expect("close");
}

#[test]
fn record_writes_the_unrecorded_default_once_and_each_later_change() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let path = store.path();
    store.record_thinking_level("").expect("record the default");
    assert_eq!(store.recorded_thinking_level().as_deref(), Some(""));
    assert_eq!(recorded_levels(&path), ["off"]);
    store.record_thinking_level("").expect("already recorded");
    assert_eq!(recorded_levels(&path), ["off"]);
    store.record_thinking_level("medium").expect("change");
    store
        .record_thinking_level("medium")
        .expect("already recorded");
    assert_eq!(recorded_levels(&path), ["off", "medium"]);
    assert_eq!(store.recorded_thinking_level().as_deref(), Some("medium"));
    store.close().expect("close");
    assert_eq!(reopened_level(&path).as_deref(), Some("medium"));
}

#[test]
fn a_file_with_an_unknown_pi_level_does_not_open() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    store.update_thinking_level("high").expect("high");
    let path = store.path();
    store.close().expect("close");
    let contents = fs::read_to_string(&path).expect("read");
    let replaced = contents.replace(r#""thinkingLevel":"high""#, r#""thinkingLevel":"bogus""#);
    assert_ne!(replaced, contents);
    fs::write(&path, replaced).expect("write");
    let error = Store::open(&path).map(|_| ()).expect_err("unknown level");
    assert!(
        error
            .to_string()
            .contains("invalid thinking level: must be one of off, low, medium, high, xhigh, max"),
        "{error}"
    );
}
