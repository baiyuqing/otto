//! Tests for guidance reads (`App::apply_steering`), surface transitions,
//! periodic surface reads and approval polls (`app/requests.rs`).

use super::*;

fn ids(messages: &[SteerMessage]) -> Vec<u64> {
    messages.iter().map(|message| message.id).collect()
}

fn with_input(id: u64, text: &str, status: Status, input_id: &str) -> SteerMessage {
    SteerMessage {
        input_id: input_id.into(),
        ..steer(id, text, status)
    }
}

fn user_row(text: &str, input_id: &str) -> Entry {
    Entry {
        kind: Some(EntryKind::User),
        raw: text.into(),
        input_id: input_id.into(),
        ..Entry::default()
    }
}

fn surface_keys(app: &App) -> Vec<String> {
    app.surfaces
        .iter()
        .map(|surface| surface.model.key())
        .collect()
}

fn push_probe(app: &mut App, key: &'static str) -> u64 {
    app.transition(
        0,
        Transition::Push(probe(key, View::default(), Arc::new(AtomicUsize::new(0)))),
    );
    app.top_id().unwrap()
}

/// A message already represented by its delivery notification is not shown
/// again as a pending row.
#[test]
fn a_delivered_message_already_shown_stays_out_of_the_pending_rows() {
    let (mut app, _remote) = super::app();
    app.delivered_steers.insert(1);
    app.delivered_steers.insert(9);
    app.apply_steering(vec![steer(1, "use the main branch", Status::Delivered)]);
    assert!(app.pending_steers.is_empty());
    assert_eq!(
        app.delivered_steers.iter().copied().collect::<Vec<_>>(),
        [1],
        "ids the run no longer reports are forgotten"
    );
}

/// A discarded admission of a tracked input leaves an uncertain row for
/// `/inputs`; one of an input this TUI never tracked leaves none.
#[test]
fn a_discarded_tracked_input_becomes_an_uncertain_row() {
    let (mut app, _remote) = super::app();
    app.pending_steers = vec![with_input(1, "draft text", Status::Queued, "in_1")];
    app.apply_steering(vec![with_input(1, "draft text", Status::Discarded, "in_1")]);
    assert_eq!(
        app.pinned_inputs.rows(&app.queued_input),
        [PinnedRow {
            phase: InputPhase::Uncertain,
            input_id: Some("in_1".into()),
            text: "draft text".into(),
        }]
    );

    let (mut app, _remote) = super::app();
    app.pending_steers = vec![with_input(1, "other text", Status::Queued, "in_other")];
    app.apply_steering(vec![with_input(2, "draft text", Status::Discarded, "in_1")]);
    assert!(app.pinned_inputs.rows(&app.queued_input).is_empty());
}

/// A delivered message whose input id already has a transcript row is
/// resolved; a queued one with the same row, or a delivered one without a
/// row, stays pending.
#[test]
fn a_delivered_input_is_resolved_by_its_transcript_row() {
    let (mut app, _remote) = super::app();
    app.entries.push(user_row("draft text", "in_1"));
    app.apply_steering(vec![with_input(5, "draft text", Status::Delivered, "in_1")]);
    assert!(app.pending_steers.is_empty());
    assert!(app.delivered_steers.contains(&5));

    let (mut app, _remote) = super::app();
    app.entries.push(user_row("draft text", "in_1"));
    app.apply_steering(vec![with_input(5, "draft text", Status::Queued, "in_1")]);
    assert_eq!(ids(&app.pending_steers), [5]);

    let (mut app, _remote) = super::app();
    app.push_system("a notice without an input id");
    app.apply_steering(vec![with_input(5, "draft text", Status::Delivered, "in_1")]);
    assert_eq!(ids(&app.pending_steers), [5]);
    assert!(!app.delivered_steers.contains(&5));
}

/// Without input ids, each user row with the text resolves one first-observed
/// delivered message; repeated text is not collapsed.
#[test]
fn delivered_messages_without_ids_are_matched_one_per_user_row() {
    let (mut app, _remote) = super::app();
    app.entries.push(user_row("again", ""));
    app.apply_steering(vec![
        steer(1, "again", Status::Delivered),
        steer(2, "again", Status::Delivered),
    ]);
    assert_eq!(ids(&app.pending_steers), [2]);
    assert!(app.delivered_steers.contains(&1));
    assert!(!app.delivered_steers.contains(&2));
}

/// `NEW MESSAGES BELOW` is raised only for a newly seen message in a scrolled
/// viewport.
#[test]
fn new_guidance_raises_new_messages_only_in_a_scrolled_view() {
    let (mut app, _remote) = super::app();
    app.apply_steering(vec![steer(1, "first", Status::Queued)]);
    assert!(!app.new_messages, "a bottom-following view shows it");

    app.scroll = Some(0);
    app.apply_steering(vec![steer(1, "first", Status::Queued)]);
    assert!(!app.new_messages, "the message was already shown");

    app.apply_steering(vec![
        steer(1, "first", Status::Queued),
        steer(2, "second", Status::Queued),
    ]);
    assert!(app.new_messages);
}

/// The queued guidance stays the same item while its id stays queued; only a
/// replaced item is resolved, which ends the wait for its echo.
#[test]
fn queued_guidance_is_resolved_only_when_another_item_replaces_it() {
    let (mut app, _remote) = super::app();
    app.queued_steer = Some(steer(1, "hold on", Status::Queued));
    app.awaiting_user_echo = Some("hold on".into());
    app.apply_steering(vec![steer(1, "hold on", Status::Queued)]);
    assert_eq!(app.awaiting_user_echo.as_deref(), Some("hold on"));

    app.apply_steering(vec![
        steer(1, "hold on", Status::Withdrawn),
        steer(2, "something else", Status::Queued),
    ]);
    assert_eq!(app.queued_steer.as_ref().map(|steer| steer.id), Some(2));
    assert_eq!(app.awaiting_user_echo, None);
}

/// Closing a surface drops its outstanding reads and nothing else.
#[test]
fn closing_a_surface_drops_only_its_pending_reads() {
    let (mut app, _remote) = super::app();
    let id = push_probe(&mut app, "panel");
    app.enqueue(id, Request::Sessions);
    app.refresh_steering();
    let steering = (0, app.generations[&0]);
    assert!(app.pending.iter().any(|(surface, _)| *surface == id));
    app.transition(id, Transition::Close);
    assert_eq!(app.pending.iter().copied().collect::<Vec<_>>(), [steering]);
}

/// Closing an approval panel removes that request from the stale snapshot and
/// polls the approvals again.
#[test]
fn closing_an_approval_panel_drops_it_from_the_snapshot_and_polls() {
    let (mut app, _remote) = super::app();
    app.sync_shared_approval(&[approval("a1"), approval("a2")]);
    assert_eq!(surface_keys(&app), ["approval:a1"]);
    let id = app.top_id().unwrap();
    app.requests.clear();
    app.transition(id, Transition::Close);
    let snapshot: Vec<_> = app
        .approval_snapshot
        .iter()
        .map(|request| request.id.as_str())
        .collect();
    assert_eq!(snapshot, ["a2"]);
    assert!(matches!(
        commands(&app).as_slice(),
        [Request::ApprovalSnapshot]
    ));
}

#[test]
fn close_flow_closes_the_flow_of_the_given_surface() {
    let (mut app, _remote) = super::app();
    push_probe(&mut app, "first");
    let second = push_probe(&mut app, "second");
    app.transition(second, Transition::CloseFlow);
    assert_eq!(surface_keys(&app), ["first"]);
}

/// A periodic surface whose reads come from `refresh`, not from `start`.
struct Ticker;
impl Presenter for Ticker {
    fn key(&self) -> String {
        "ticker".into()
    }
    fn view(&self) -> View {
        View::default()
    }
    fn activate(&mut self, _: Activation) -> Transition {
        Transition::Stay
    }
    fn receive(&mut self, _: Reply) -> Transition {
        Transition::Stay
    }
    fn start(&mut self) -> Option<Request> {
        None
    }
    fn refresh(&self) -> Option<Request> {
        Some(Request::ApprovalActivity)
    }
    fn periodic(&self) -> bool {
        true
    }
}

fn reads(app: &App, surface: u64) -> usize {
    app.requests
        .iter()
        .filter(|(ticket, _)| ticket.surface == surface)
        .count()
}

/// A periodic surface keeps at most one read in flight; reads of other
/// surfaces do not hold it back.
#[test]
fn a_periodic_surface_keeps_one_read_in_flight() {
    let (mut app, _remote) = super::app();
    app.transition(0, Transition::Push(Box::new(Ticker)));
    let id = app.top_id().unwrap();
    assert_eq!(reads(&app, id), 1, "opening the surface reads it");
    app.tick_features();
    assert_eq!(reads(&app, id), 1, "a read is already in flight");

    let (ticket, _) = app.requests.pop().unwrap();
    app.apply_completion(Completion {
        ticket,
        mutation: false,
        result: Ok(Reply::Sessions(Vec::new())),
    });
    app.refresh_steering();
    app.tick_features();
    assert_eq!(reads(&app, id), 1, "the next tick reads again");
}

/// One approval poll is outstanding at a time; other surfaces' reads do not
/// hold it back.
#[test]
fn approval_polls_are_bounded_to_one_outstanding_request() {
    let (mut app, _remote) = super::app();
    let panel = push_probe(&mut app, "panel");
    app.enqueue(panel, Request::Sessions);
    app.request_approvals();
    app.request_approvals();
    let polls = commands(&app)
        .iter()
        .filter(|request| matches!(request, Request::ApprovalSnapshot))
        .count();
    assert_eq!(polls, 1);
}
