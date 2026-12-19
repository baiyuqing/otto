//! The `ScheduleStore` port implementation forwards every call to the
//! inherent store operation. These tests call the store through
//! `&dyn ScheduleStore`, the way the worker and the tools call it.

use super::*;

fn port(store: &Store) -> &dyn ScheduleStore {
    store
}

#[test]
fn a_client_registered_through_the_port_claims_its_destination() {
    let store = store();
    let now = now_ms();
    let created = store
        .create(new_item(Kind::Text, "for the client", now), now)
        .unwrap();
    port(&store)
        .register_delivery_client("client", &[origin()], now)
        .unwrap();
    let claimed = store
        .claim_deliveries(&Scope::DeliveryClient("client".into()), ANY_LEASE, 10, now)
        .unwrap();
    assert_eq!(
        claimed.iter().map(|row| row.id).collect::<Vec<_>>(),
        [created.id]
    );
}

#[test]
fn a_refresh_through_the_port_extends_the_client_lease_by_90_seconds() {
    let store = store();
    let now = now_ms();
    store
        .register_delivery_client("client", &[origin()], now)
        .unwrap();
    store
        .create(new_item(Kind::Text, "late", now), now)
        .unwrap();
    // Registered at `now`, the lease ends at now + 90 s; refreshed at
    // now + 60 s, it ends at now + 150 s.
    port(&store)
        .refresh_delivery_client("client", now + TimeDelta::seconds(60))
        .unwrap();
    let claimed = store
        .claim_deliveries(
            &Scope::DeliveryClient("client".into()),
            ANY_LEASE,
            10,
            now + TimeDelta::seconds(120),
        )
        .unwrap();
    assert_eq!(
        claimed
            .iter()
            .map(|row| row.body.as_str())
            .collect::<Vec<_>>(),
        ["late"]
    );
}

#[tokio::test]
async fn an_unregister_through_the_port_removes_the_client_and_wakes_workers() {
    let store = store();
    let now = now_ms();
    store
        .register_delivery_client("client", &[origin()], now)
        .unwrap();
    store
        .create(new_item(Kind::Text, "orphan", now), now)
        .unwrap();
    let notified = port(&store).notifier().notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    port(&store).unregister_delivery_client("client").unwrap();
    tokio::time::timeout(Duration::from_secs(2), notified)
        .await
        .expect("unregistering wakes the waiting workers");
    assert!(
        store
            .claim_deliveries(&Scope::DeliveryClient("client".into()), ANY_LEASE, 10, now)
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn the_port_notifier_is_the_one_create_and_cancel_wake() {
    let store = store();
    let now = now_ms();
    let notified = port(&store).notifier().notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    let created = store.create(new_item(Kind::Text, "x", now), now).unwrap();
    tokio::time::timeout(Duration::from_secs(2), notified)
        .await
        .expect("create wakes a waiter of the port notifier");

    let notified = store.notifier().notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    store.cancel(&origin(), created.id, now).unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(2), notified)
        .await
        .expect("cancel wakes a waiter of the inherent notifier");
}

#[test]
fn a_run_claim_through_the_port_returns_the_item_with_a_15_minute_lease() {
    let store = store();
    let now = now_ms();
    let created = store
        .create(new_item(Kind::Prompt, "check", now), now)
        .unwrap();
    let claimed = port(&store)
        .claim_run(&Scope::Any, Some("/work"), now)
        .unwrap()
        .expect("the due prompt item is claimed");
    assert_eq!(
        claimed,
        Item {
            claimed_until: now + TimeDelta::minutes(15),
            ..created
        }
    );
}

#[test]
fn next_due_through_the_port_is_the_earliest_claimable_instant() {
    let store = store();
    let now = now_ms();
    let due = now + TimeDelta::seconds(45);
    store
        .create(new_item(Kind::Text, "soon", due), now)
        .unwrap();
    assert_eq!(port(&store).next_due(now).unwrap(), Some(due));
}

#[test]
fn writebacks_through_the_port_are_listed_until_marked_appended() {
    let store = store();
    let now = now_ms();
    let created = store
        .create(new_item(Kind::Text, "hello", now), now)
        .unwrap();
    store
        .claim_deliveries(&Scope::Any, ANY_LEASE, 1, now)
        .unwrap();
    let delivered_at = now + TimeDelta::seconds(1);
    assert!(store.delivered(created.id, now, delivered_at).unwrap());
    assert_eq!(
        port(&store)
            .pending_writebacks(&origin(), "sess-1", 10)
            .unwrap(),
        [Delivery {
            item_id: created.id,
            due_at: now,
            origin: origin(),
            session_id: "sess-1".into(),
            text: "⏰ hello".into(),
            delivered_at,
        }]
    );
    port(&store).mark_appended(created.id, now).unwrap();
    assert!(
        store
            .pending_writebacks(&origin(), "sess-1", 10)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn opening_a_store_in_an_existing_directory_makes_the_directory_private() {
    let directory = tempfile::tempdir().unwrap();
    let parent = directory.path().join("existing");
    std::fs::create_dir(&parent).unwrap();
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
    drop(Store::open(&parent.join("schedule.db")).unwrap());
    let mode = std::fs::metadata(&parent).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
}
