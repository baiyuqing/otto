use super::super::lifecycle::list_request;
use super::*;

fn open_without_wait() -> (tempfile::TempDir, FileStore) {
    let (dir, store) = open_temp();
    let options = MemoryOptions {
        busy_timeout: Duration::ZERO,
        ..MemoryOptions::default()
    };
    let store = FileStore::open(store.root(), options).unwrap();
    (dir, store)
}

#[test]
fn reads_take_no_lock_while_all_evidence_is_current() {
    let (_dir, store) = open_without_wait();
    let scope = user(&store);
    let source = put(&store, "a", &scope, "", "source");
    let dependent = dependent(&store, &scope, "b", &source);
    let _held = acquire(store.root(), Duration::ZERO).unwrap();
    assert_eq!(get(&store, &dependent).state(), RecordState::Active);
    assert_eq!(store.list(&list_request(&scope)).unwrap().records.len(), 2);
}

#[test]
fn automatic_reconcile_distinguishes_lock_failure_write_and_clean_read() {
    use crate::memory::repository::MemoryStore;
    use otto_core::agent::memory::{MemoryOutcome, MemoryStage};
    let (_dir, store) = open_without_wait();
    let scope = user(&store);
    let (mut source, _, _) = chain(&store);
    source.revision += 1;
    store.put_record(&source).unwrap();
    let query = request(vec![scope], "");
    let observations = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let captured = observations.clone();
    let observe = move |stage, outcome, elapsed: Option<Duration>| {
        assert_eq!(stage, MemoryStage::Reconcile);
        assert!(elapsed.is_some());
        captured.lock().unwrap().push(outcome);
    };
    let held = acquire(store.root(), Duration::ZERO).unwrap();
    assert_eq!(
        store.retrieve_for_turn(&query, &observe).unwrap_err().kind,
        ErrorKind::Busy
    );
    drop(held);
    store.retrieve_for_turn(&query, &observe).unwrap();
    store.retrieve_for_turn(&query, &observe).unwrap();
    assert_eq!(
        *observations.lock().unwrap(),
        [
            MemoryOutcome::Failure,
            MemoryOutcome::Written,
            MemoryOutcome::Unchanged
        ]
    );
}

#[test]
fn automatic_reconcile_fixture_latency_distribution() {
    use crate::memory::repository::MemoryStore;
    use otto_core::agent::memory::{MemoryOutcome, MemoryStage};
    use std::sync::{Arc, Mutex};

    const RUNS: usize = 8;
    let samples = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&samples);
    let observe = move |stage, outcome, elapsed: Option<Duration>| {
        assert_eq!(stage, MemoryStage::Reconcile);
        observed.lock().unwrap().push((outcome, elapsed.unwrap()));
    };

    for _ in 0..RUNS {
        let (_dir, store) = open_without_wait();
        let (mut source, _, _) = chain(&store);
        source.revision += 1;
        store.put_record(&source).unwrap();
        let query = request(vec![source.scope], "");

        let held = acquire(store.root(), Duration::ZERO).unwrap();
        assert_eq!(
            store.retrieve_for_turn(&query, &observe).unwrap_err().kind,
            ErrorKind::Busy
        );
        drop(held);
        store.retrieve_for_turn(&query, &observe).unwrap();
        store.retrieve_for_turn(&query, &observe).unwrap();
    }

    let samples = samples.lock().unwrap();
    assert_eq!(samples.len(), 3 * RUNS);
    for outcome in [
        MemoryOutcome::Failure,
        MemoryOutcome::Written,
        MemoryOutcome::Unchanged,
    ] {
        let mut durations: Vec<_> = samples
            .iter()
            .filter_map(|&(observed, elapsed)| (observed == outcome).then_some(elapsed))
            .collect();
        durations.sort_unstable();
        let n = durations.len();
        assert_eq!(n, RUNS, "{outcome:?}");
        // Nearest-rank percentiles; no wall-clock thresholds in the test.
        eprintln!(
            "reconcile {outcome:?}: n={n} min={}ns p50={}ns p95={}ns max={}ns",
            durations[0].as_nanos(),
            durations[n.div_ceil(2) - 1].as_nanos(),
            durations[(95 * n).div_ceil(100) - 1].as_nanos(),
            durations[n - 1].as_nanos(),
        );
    }
}

#[test]
fn a_read_that_must_reconcile_takes_the_lock() {
    let (_dir, store) = open_without_wait();
    let scope = user(&store);
    let source = put(&store, "a", &scope, "", "source");
    let dependent = dependent(&store, &scope, "b", &source);
    let mut newer = source.clone();
    newer.revision += 1;
    store.put_record(&newer).unwrap();
    let reference = record_ref(&scope, &dependent.id);
    let held = acquire(store.root(), Duration::ZERO).unwrap();
    assert_eq!(store.get(&reference).unwrap_err().kind, ErrorKind::Busy);
    drop(held);
    assert_eq!(
        store.get(&reference).unwrap().state(),
        RecordState::NeedsReview
    );
}
