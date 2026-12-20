//! The `/session` popup frame, its action labels and the recorded usage scopes.

use otto_controller::Info;
use otto_usage::{RecordedUsage, TokenPair};

use super::Presenter;
use super::session_details::SessionDetails;

fn pair(input: i64, output: i64) -> TokenPair {
    TokenPair { input, output }
}

#[test]
fn the_session_popup_is_titled_and_labels_both_copy_actions() {
    let view = SessionDetails::new(&Info::default()).view();
    assert_eq!(view.title, "Session");
    assert_eq!(
        view.actions
            .iter()
            .map(|action| (action.id.as_str(), action.label.as_str(), action.enabled))
            .collect::<Vec<_>>(),
        [
            ("session-copy-id", "Copy Session ID", true),
            ("session-copy-details", "Copy all displayed details", true),
        ]
    );
}

#[test]
fn recorded_usage_always_lists_main_and_sub_and_lists_other_only_when_it_is_nonzero() {
    let info = |other: TokenPair| Info {
        recorded_usage: Some(RecordedUsage {
            main: pair(10, 1),
            children: pair(0, 0),
            other,
            total: pair(10 + other.input, 1 + other.output),
            cached_input_tokens: None,
        }),
        ..Info::default()
    };
    let document = SessionDetails::new(&info(pair(0, 0))).view().document;
    assert!(
        document.contains(
            "Cumulative usage (recorded input/output): 10/1\n  main 10/1\n  sub 0/0\n  cached unknown"
        ),
        "{document}"
    );
    assert!(!document.contains("other"), "{document}");

    let document = SessionDetails::new(&info(pair(5, 0))).view().document;
    assert!(
        document.contains(
            "Cumulative usage (recorded input/output): 15/1\n  main 10/1\n  sub 0/0\n  other 5/0\n  cached unknown"
        ),
        "{document}"
    );
}
