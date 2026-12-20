//! Classification of queued items and the queries on the queue.

use super::*;

fn items(queue: &QueuedInput) -> Vec<QueuedItem> {
    queue.items().cloned().collect()
}

#[test]
fn text_without_an_input_id_is_a_command_only_when_it_starts_with_a_slash() {
    let mut queue = QueuedInput::default();
    queue.queue("/model".into(), None);
    queue.queue("下一轮".into(), None);
    queue.queue("/本地".into(), Some("in-1".into()));
    assert_eq!(
        items(&queue),
        vec![
            QueuedItem::Command("/model".into()),
            QueuedItem::Prompt("下一轮".into()),
            QueuedItem::LocalPrompt {
                text: "/本地".into(),
                input_id: "in-1".into(),
            },
        ]
    );
}

#[test]
fn is_prompt_reports_whether_the_first_item_is_prompt_text() {
    let mut queue = QueuedInput::default();
    assert!(!queue.is_prompt());
    queue.queue("/model".into(), None);
    assert!(!queue.is_prompt());
    queue.queue_first("文字".into(), None);
    assert!(queue.is_prompt());
    queue.clear();
    queue.queue("本地".into(), Some("in-1".into()));
    assert!(queue.is_prompt());
}

#[test]
fn contains_id_matches_only_local_prompts_with_that_id() {
    let mut queue = QueuedInput::default();
    queue.queue("in-1".into(), None);
    queue.queue("本地".into(), Some("in-2".into()));
    assert!(queue.contains_id("in-2"));
    assert!(!queue.contains_id("in-1"));
    assert!(!queue.contains_id("in-3"));
}
