//! Cache lifetime and file size bounds of `load`, on a temporary directory.

use super::*;
use crate::catalog::CatalogModel;

const IDENTITY: &str = "fixture-identity";

fn catalog() -> ModelCatalog {
    ModelCatalog {
        models: vec![CatalogModel {
            id: "fixture-model".into(),
            metadata: serde_json::Map::new(),
        }],
        omitted: 0,
    }
}

fn entry_json(fetched_at: u64) -> Vec<u8> {
    serde_json::to_vec(&Entry {
        identity: IDENTITY.into(),
        fetched_at,
        catalog: catalog(),
    })
    .unwrap()
}

fn loaded_ids(path: &Path) -> Option<Vec<String>> {
    load(path, IDENTITY).map(|c| c.models.into_iter().map(|m| m.id).collect())
}

#[test]
fn the_cache_lifetime_is_three_days() {
    assert_eq!(TTL, Duration::from_secs(259_200));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.json");
    let now = now().unwrap();
    std::fs::write(&path, entry_json(now - TTL.as_secs() + 60)).unwrap();
    assert_eq!(loaded_ids(&path), Some(vec!["fixture-model".to_string()]));
    std::fs::write(&path, entry_json(now - TTL.as_secs() - 60)).unwrap();
    assert_eq!(loaded_ids(&path), None);
}

#[test]
fn an_entry_exactly_one_lifetime_old_is_still_valid() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.json");
    // The age is computed from the wall clock in whole seconds. A run in
    // which the second changed between writing and loading is discarded.
    for _ in 0..20 {
        let before = now().unwrap();
        std::fs::write(&path, entry_json(before - TTL.as_secs())).unwrap();
        let result = loaded_ids(&path);
        if now().unwrap() == before {
            assert_eq!(result, Some(vec!["fixture-model".to_string()]));
            return;
        }
    }
    panic!("the wall clock second changed during every attempt");
}

/// A valid entry that is exactly `MAX_BODY` bytes long: the padding is JSON
/// whitespace before the closing brace, so the last byte is `}`.
fn entry_of_exactly_the_limit() -> Vec<u8> {
    let mut bytes = entry_json(now().unwrap());
    let close = bytes.pop().unwrap();
    assert_eq!(close, b'}');
    bytes.resize(MAX_BODY - 1, b' ');
    bytes.push(close);
    bytes
}

#[test]
fn a_file_of_exactly_the_size_limit_is_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.json");
    let bytes = entry_of_exactly_the_limit();
    assert_eq!(bytes.len(), MAX_BODY);
    std::fs::write(&path, bytes).unwrap();
    assert_eq!(loaded_ids(&path), Some(vec!["fixture-model".to_string()]));
}

#[test]
fn a_file_one_byte_over_the_size_limit_is_a_miss() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.json");
    // Valid JSON followed by whitespace: its first MAX_BODY bytes alone
    // would also parse, so only the size check makes it a miss.
    let mut bytes = entry_json(now().unwrap());
    bytes.resize(MAX_BODY + 1, b' ');
    std::fs::write(&path, bytes).unwrap();
    assert_eq!(loaded_ids(&path), None);
}
