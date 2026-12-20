//! Tests of the notice queue and the controller's notice and wake-reply queues.

use super::*;

fn notice(id: u64, text: &str) -> Notice {
    Notice {
        id,
        text: text.to_owned(),
        presentation_origin: String::new(),
    }
}

#[test]
fn since_returns_the_lines_after_an_id_for_every_reader_and_the_newest_id() {
    let notices = Notices::new();
    notices.push("first".into());
    notices.push("second".into());
    notices.push_terminal("terminal only".into());
    notices.push("third".into());
    assert_eq!(
        notices.since(0),
        (
            vec![notice(1, "first"), notice(2, "second"), notice(4, "third")],
            4
        )
    );
    assert_eq!(
        notices.since(2),
        (vec![notice(4, "third")], 4),
        "the line with the given id is not repeated"
    );
    assert_eq!(notices.since(4), (Vec::new(), 4));
}

#[test]
fn the_queue_keeps_the_newest_twenty_lines() {
    let notices = Notices::new();
    for index in 1..=3 {
        notices.push(format!("line {index}"));
    }
    assert_eq!(notices.take(), ["line 1", "line 2", "line 3"]);
    for index in 1..=21 {
        notices.push(format!("line {index}"));
    }
    let (lines, last) = notices.since(0);
    assert_eq!(last, 24);
    assert_eq!(lines.len(), MAXIMUM_NOTICES);
    assert_eq!(lines.first(), Some(&notice(5, "line 2")));
    assert_eq!(lines.last(), Some(&notice(24, "line 21")));
}

#[test]
fn every_queued_line_advances_the_change_signal() {
    let notices = Notices::new();
    let receiver = notices.signal.subscribe();
    notices.push("first".into());
    notices.push_terminal("second".into());
    assert_eq!(*receiver.borrow(), 2);
}

#[tokio::test]
async fn the_test_support_pushes_reach_their_queues() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = crate::fixtures::controller(workspace.path(), sessions.path()).await;
    let changed = controller.notices_changed();
    controller.push_notice("background notice");
    assert_eq!(*changed.borrow(), 1);
    assert_eq!(controller.take_notices(), ["background notice"]);
    controller.push_wake_reply("wake reply");
    assert_eq!(
        controller.wake_replies_since(0),
        (vec![(1, "wake reply".to_owned())], 1)
    );
}
