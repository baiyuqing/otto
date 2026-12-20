//! When `poll_observer` sends a snapshot read, and which completions
//! `complete_observer` applies.
use super::*;
use otto_subagent::{
    record::TaskRow,
    tasks::observed::{ObserverSnapshot, ObserverTask},
};

/// An attached app on the observer screen with nothing pending and no refresh yet.
fn observing(remote: &Remote) -> App {
    let mut app = App::new(&Backend::Attach(remote));
    app.screen = Screen::Observer;
    app
}

fn snapshot_reads(app: &App) -> usize {
    app.requests
        .iter()
        .filter(|(ticket, request)| {
            ticket.surface == OBSERVER_SURFACE && matches!(request, Request::ObserverSnapshot)
        })
        .count()
}

fn snapshot(app: &App, task: &str) -> ObserverSnapshot {
    ObserverSnapshot {
        tasks: vec![ObserverTask {
            row: TaskRow {
                task_id: task.into(),
                parent_session: app.info.session_id.clone(),
                status: "running".into(),
                ..TaskRow::default()
            },
            entries: Vec::new(),
            missing: false,
        }],
        truncated: false,
    }
}

fn complete(app: &mut App, ticket: &Ticket, result: Result<Reply, String>) {
    app.apply_completion(Completion {
        ticket: ticket.clone(),
        mutation: false,
        result,
    });
}

#[test]
fn an_idle_connected_observer_screen_sends_one_snapshot_read() {
    let remote = Remote::offline(Vec::new());
    let mut app = observing(&remote);
    app.poll_observer();
    assert_eq!(snapshot_reads(&app), 1);
    assert_eq!(app.requests.len(), 1);
}

#[test]
fn a_disconnected_app_sends_no_snapshot_read() {
    let remote = Remote::offline(Vec::new());
    let mut app = observing(&remote);
    app.connected = false;
    app.poll_observer();
    assert!(app.requests.is_empty());
}

/// A pending session change makes the current scope uncertain until it completes.
#[test]
fn a_pending_session_change_defers_the_snapshot_read() {
    let remote = Remote::offline(Vec::new());
    let mut app = observing(&remote);
    app.session_changes.insert((7, 1));
    app.poll_observer();
    assert!(app.requests.is_empty());
}

#[test]
fn an_outstanding_snapshot_read_is_not_duplicated() {
    let remote = Remote::offline(Vec::new());
    let mut app = observing(&remote);
    app.poll_observer();
    app.requests.clear();
    app.observer_refreshed = None;
    app.poll_observer();
    assert!(app.requests.is_empty());
}

/// Reads are at least `OBSERVER_REFRESH` (300 ms) apart.
#[test]
fn a_read_waits_for_the_refresh_interval_after_the_previous_one() {
    let remote = Remote::offline(Vec::new());
    let mut app = observing(&remote);
    app.observer_refreshed = Some(Instant::now());
    app.poll_observer();
    assert!(app.requests.is_empty(), "the interval has not passed");
    app.observer_refreshed = Some(
        Instant::now()
            .checked_sub(Duration::from_secs(1))
            .expect("monotonic clock older than one second"),
    );
    app.poll_observer();
    assert_eq!(snapshot_reads(&app), 1, "the interval has passed");
}

#[test]
fn a_snapshot_reply_replaces_panes_and_clears_the_error() {
    let remote = Remote::offline(Vec::new());
    let mut app = observing(&remote);
    app.poll_observer();
    let (ticket, _) = app.requests.pop().unwrap();
    app.observer.error = Some("earlier failure".into());
    let reply = snapshot(&app, "child-1");
    complete(&mut app, &ticket, Ok(Reply::ObserverSnapshot(reply)));
    assert_eq!(app.observer.error, None);
    let tasks: Vec<_> = app
        .observer
        .panes
        .iter()
        .map(|pane| pane.row.task_id.as_str())
        .collect();
    assert_eq!(tasks, ["child-1"]);
}

#[test]
fn a_reply_of_another_kind_is_reported_as_invalid() {
    let remote = Remote::offline(Vec::new());
    let mut app = observing(&remote);
    app.poll_observer();
    let (ticket, _) = app.requests.pop().unwrap();
    complete(&mut app, &ticket, Ok(Reply::SandboxPath("/tmp".into())));
    assert_eq!(
        app.observer.error.as_deref(),
        Some("Invalid observer response; reconnect and retry")
    );
}

/// A ticket is applied once: a repeated completion of the same ticket is ignored.
#[test]
fn a_repeated_completion_of_the_same_ticket_is_ignored() {
    let remote = Remote::offline(Vec::new());
    let mut app = observing(&remote);
    app.poll_observer();
    let (ticket, _) = app.requests.pop().unwrap();
    let reply = snapshot(&app, "child-1");
    complete(&mut app, &ticket, Ok(Reply::ObserverSnapshot(reply)));
    complete(&mut app, &ticket, Err("late duplicate".into()));
    assert_eq!(app.observer.error, None);
    assert_eq!(app.observer.panes.len(), 1);
}

/// Only the newest observer read is applied; an older pending read is stale.
#[test]
fn only_the_newest_of_two_pending_reads_is_applied() {
    let remote = Remote::offline(Vec::new());
    let mut app = observing(&remote);
    app.enqueue(OBSERVER_SURFACE, Request::ObserverSnapshot);
    app.enqueue(OBSERVER_SURFACE, Request::ObserverSnapshot);
    let (newer, _) = app.requests.pop().unwrap();
    let (older, _) = app.requests.pop().unwrap();
    assert!(older.generation < newer.generation);
    complete(&mut app, &older, Err("stale failure".into()));
    assert_eq!(app.observer.error, None);
    complete(&mut app, &newer, Err("current failure".into()));
    assert_eq!(app.observer.error.as_deref(), Some("current failure"));
}
