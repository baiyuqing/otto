//! OSC 7501 records for approval id tracking, the `agent_started` frame, sink
//! selection by `enable` and `suspend` without a terminal sink.
use super::*;

fn output(status: &mut Status) -> String {
    let mut bytes = Vec::new();
    status.flush(&mut bytes);
    String::from_utf8(bytes).unwrap()
}

const WORKING: &str = "\x1b]7501;state=working:app=otto\x1b\\";
const IDLE: &str = "\x1b]7501;state=idle:app=otto\x1b\\";
const BLOCKED: &str = "\x1b]7501;state=blocked:kind=permission:app=otto\x1b\\";

fn approval(event_type: &str, id: &str) -> WireEvent {
    WireEvent {
        event_type: event_type.into(),
        approval_id: id.into(),
        ..WireEvent::default()
    }
}

/// Reads the sink `enable` selected and turns it off, so that dropping the
/// status writes nothing to the real stdout.
fn take_sink(status: &mut Status) -> Sink {
    let selected = status.sink;
    status.sink = Sink::Off;
    selected
}

#[test]
fn agent_started_frame_reports_working() {
    let mut status = Status::default();
    assert_eq!(output(&mut status), IDLE);
    status.observe(&WireEvent {
        event_type: "agent_started".into(),
        ..WireEvent::default()
    });
    assert_eq!(output(&mut status), WORKING);
}

/// A second request adds its id; the status returns to working only after
/// both requests are decided, in either order.
#[test]
fn a_second_approval_request_keeps_the_first_pending() {
    let mut status = Status::default();
    output(&mut status);
    status.set(State::Working);
    status.observe(&approval(APPROVAL_REQUESTED, "one"));
    status.observe(&approval(APPROVAL_REQUESTED, "two"));
    assert_eq!(output(&mut status), WORKING.to_owned() + BLOCKED);
    status.observe(&approval(APPROVAL_DECIDED, "two"));
    assert_eq!(output(&mut status), "", "request one is still pending");
    status.observe(&approval(APPROVAL_DECIDED, "one"));
    assert_eq!(output(&mut status), WORKING);
}

/// Setting the blocked state again keeps the ids that are already pending.
#[test]
fn setting_blocked_again_keeps_the_pending_approval_ids() {
    let mut status = Status::default();
    output(&mut status);
    status.observe(&approval(APPROVAL_REQUESTED, "one"));
    status.observe(&approval(APPROVAL_REQUESTED, "two"));
    assert_eq!(output(&mut status), BLOCKED);
    status.set(State::BlockedPermission);
    assert_eq!(output(&mut status), "");
    status.observe(&approval(APPROVAL_DECIDED, "one"));
    assert_eq!(output(&mut status), "", "request two is still pending");
    status.observe(&approval(APPROVAL_DECIDED, "two"));
    assert_eq!(output(&mut status), WORKING);
}

/// `enable` turns output on only when stdin and stdout are both terminals.
/// The expected sink is computed from this process's own streams.
#[test]
fn enable_selects_the_sink_from_the_process_terminals() {
    let terminals = io::stdin().is_terminal() && io::stdout().is_terminal();
    let expected = if terminals { Sink::On } else { Sink::Off };
    let mut status = Status::default();
    status.sink = if terminals { Sink::Off } else { Sink::On };
    status.enable();
    assert_eq!(take_sink(&mut status), expected);
}

#[test]
fn enable_never_reopens_a_failed_sink() {
    let mut status = Status::default();
    status.sink = Sink::Failed;
    status.enable();
    assert_eq!(take_sink(&mut status), Sink::Failed);
}

/// Without a terminal sink, `suspend` writes nothing and leaves the queued
/// records for a later flush.
#[test]
fn suspend_without_a_terminal_sink_keeps_the_queued_records() {
    let mut status = Status::default();
    status.set(State::Working);
    status.suspend();
    assert_eq!(status.sink, Sink::Off);
    assert_eq!(output(&mut status), IDLE.to_owned() + WORKING);
}
