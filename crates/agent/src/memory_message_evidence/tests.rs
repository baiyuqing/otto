use super::*;
use otto_core::model::{Block, Role};

fn user(blocks: Vec<Block>) -> Message {
    Message {
        role: Role::User,
        blocks,
        ..Message::default()
    }
}

#[test]
fn verification_rejects_a_copied_or_rewritten_memory_message() {
    let original = user(vec![Block::text("runtime memory")]);
    let request = Request {
        messages: vec![original.clone(), user(vec![Block::text("question")])],
        ..Request::default()
    };
    assert_eq!(
        MemoryMessageEvidence::verify(Some(0), Some(&original), &request, &request).index(),
        Some(0)
    );

    let duplicate = Request {
        messages: vec![
            original.clone(),
            user(vec![Block::text("runtime "), Block::text("memory")]),
        ],
        ..Request::default()
    };
    assert!(matches!(
        MemoryMessageEvidence::verify(Some(0), Some(&original), &request, &duplicate),
        MemoryMessageEvidence::Unverified
    ));

    let rewritten = Request {
        messages: vec![user(vec![Block::text("rewrite")]), original.clone()],
        ..Request::default()
    };
    assert!(matches!(
        MemoryMessageEvidence::verify(Some(0), Some(&original), &rewritten, &rewritten),
        MemoryMessageEvidence::Unverified
    ));
    // Even if the final text matches, a change at the hook boundary is not evidence.
    assert!(matches!(
        MemoryMessageEvidence::verify(Some(0), Some(&original), &rewritten, &request),
        MemoryMessageEvidence::Unverified
    ));
    assert!(matches!(
        MemoryMessageEvidence::verify(None, None, &request, &request),
        MemoryMessageEvidence::Absent
    ));
}

#[test]
fn verification_requires_one_non_empty_text_block() {
    let question = user(vec![Block::text("question")]);
    for original in [
        user(vec![Block::text("")]),
        user(vec![Block::reasoning("memory")]),
    ] {
        let request = Request {
            messages: vec![original.clone(), question.clone()],
            ..Request::default()
        };
        assert!(matches!(
            MemoryMessageEvidence::verify(Some(0), Some(&original), &request, &request),
            MemoryMessageEvidence::Unverified
        ));
    }
}
