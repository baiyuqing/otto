//! `Store::open` directory permissions, `append_record` presence validation
//! and the zero-input boundary of the summary cache hit rate.

use super::*;
use crate::Context;

fn record(usage: Usage, usage_present: bool, cached_input_tokens_present: bool) -> UsageRecord {
    UsageRecord {
        occurred_at: chrono::Utc::now().to_rfc3339(),
        context: Context {
            session_id: "store".into(),
            ..Context::default()
        },
        kind: "provider",
        usage,
        usage_present,
        cached_input_tokens_present,
    }
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777
}

#[test]
fn open_restricts_an_existing_parent_directory_to_its_owner() {
    let directory = tempfile::tempdir().expect("directory");
    let parent = directory.path().join("existing");
    std::fs::create_dir(&parent).expect("create parent");
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755))
        .expect("widen parent");
    let path = parent.join("usage.db");

    let store = Store::open(&path).expect("open");
    store
        .append(&record(Usage::default(), true, true))
        .expect("append");

    assert_eq!(mode(&parent), 0o700);
    assert_eq!(mode(&path), 0o600);
    assert_eq!(store.summary(None).expect("summary").usage_events, 1);
}

#[test]
fn absent_usage_cannot_claim_a_cached_breakdown_or_carry_tokens() {
    let store = Store::open_in_memory().expect("store");
    let tokens = Usage {
        input_tokens: 4,
        ..Usage::default()
    };
    assert_eq!(
        store.append(&record(Usage::default(), false, true)),
        Err(Error)
    );
    assert_eq!(store.append(&record(tokens, false, false)), Err(Error));
    assert_eq!(store.summary(None).expect("summary").usage_events, 0);

    store
        .append(&record(Usage::default(), false, false))
        .expect("absent usage");
    let summary = store.summary(None).expect("summary");
    assert_eq!(summary.usage_events, 1);
    assert_eq!(summary.reported_usage_events, 0);
}

#[test]
fn reported_usage_with_zero_input_has_a_known_cache_total_but_no_hit_rate() {
    let store = Store::open_in_memory().expect("store");
    store
        .append(&record(Usage::default(), true, true))
        .expect("append");

    let summary = store.summary(Some("store")).expect("summary");
    assert_eq!(summary.reported_usage_events, 1);
    assert_eq!(summary.input_tokens, 0);
    assert_eq!(summary.cached_input_tokens, Some(0));
    assert_eq!(summary.cache_hit_rate, None);
    let daily = store.daily(2, Some("store")).expect("daily");
    assert_eq!(daily.summary, summary);
}
