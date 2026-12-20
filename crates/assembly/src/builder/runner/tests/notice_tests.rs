//! The exact text of the notice for guidance a turn dropped: the singular
//! and plural lead sentence, the quoting of each message, the 1000-character
//! bound and the count of messages past the eighth.

use super::*;
use otto_agent::steering::{Message as Guidance, Status};

const SINGULAR: &str = "1 queued guidance message for the turn that just ended was not delivered: \
the turn ended before the next safe boundary, so it was dropped. \
Send it again if it is still needed.";

fn plural(count: usize) -> String {
    format!(
        "{count} queued guidance messages for the turn that just ended were not delivered: \
         the turn ended before the next safe boundary, so they were dropped. \
         Send them again if they are still needed."
    )
}

fn guidance(texts: &[String]) -> Vec<Guidance> {
    texts
        .iter()
        .enumerate()
        .map(|(index, text)| Guidance {
            id: index as u64 + 1,
            text: text.clone(),
            status: Status::Discarded,
            input_id: String::new(),
            input_provenance: None,
        })
        .collect()
}

fn numbered(count: usize) -> Vec<String> {
    (1..=count).map(|n| format!("guidance {n}")).collect()
}

fn quoted(texts: &[String]) -> String {
    texts.iter().map(|text| format!("\n\n> {text}")).collect()
}

#[test]
fn one_dropped_message_is_announced_in_the_singular_and_quoted() {
    let notice = lost_steering_notice(&guidance(&["use the staging database".into()]));
    assert_eq!(notice, format!("{SINGULAR}\n\n> use the staging database"));
}

#[test]
fn every_line_of_a_multi_line_message_is_quoted() {
    let notice = lost_steering_notice(&guidance(&["first line\nsecond line".into()]));
    assert_eq!(notice, format!("{SINGULAR}\n\n> first line\n> second line"));
}

#[test]
fn a_message_over_1000_characters_is_cut_and_marked() {
    let notice = lost_steering_notice(&guidance(&["é".repeat(1001)]));
    assert_eq!(notice, format!("{SINGULAR}\n\n> {} […]", "é".repeat(1000)));

    let exact = lost_steering_notice(&guidance(&["é".repeat(1000)]));
    assert_eq!(exact, format!("{SINGULAR}\n\n> {}", "é".repeat(1000)));
}

#[test]
fn two_dropped_messages_are_announced_in_the_plural() {
    let texts = numbered(2);
    let notice = lost_steering_notice(&guidance(&texts));
    assert_eq!(notice, format!("{}{}", plural(2), quoted(&texts)));
}

#[test]
fn eight_dropped_messages_are_all_quoted_with_no_remainder_line() {
    let texts = numbered(8);
    let notice = lost_steering_notice(&guidance(&texts));
    assert_eq!(notice, format!("{}{}", plural(8), quoted(&texts)));
}

#[test]
fn messages_past_the_eighth_are_counted_and_not_quoted() {
    let texts = numbered(9);
    let notice = lost_steering_notice(&guidance(&texts));
    assert_eq!(
        notice,
        format!("{}{}\n\n(1 more not shown)", plural(9), quoted(&texts[..8]))
    );

    let texts = numbered(11);
    let notice = lost_steering_notice(&guidance(&texts));
    assert_eq!(
        notice,
        format!(
            "{}{}\n\n(3 more not shown)",
            plural(11),
            quoted(&texts[..8])
        )
    );
}
