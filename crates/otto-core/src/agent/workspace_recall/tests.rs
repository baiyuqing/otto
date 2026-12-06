use super::*;
use crate::agent::memory::Scope;
use crate::model::{Block, Role};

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
fn the_returned_rows_need_unambiguous_identity_and_revision() {
    let record = |id: &str, revision: Option<&str>| Record {
        id: id.into(),
        revision: revision.map(str::to_owned),
        scope: Scope {
            namespace: "workspace".into(),
            id: "fixture".into(),
        },
        ..Record::default()
    };
    let recalled = [
        record("good", Some("1")),
        record("", Some("1")),
        record("no-revision", None),
        record("duplicate", Some("1")),
        record("duplicate", Some("2")),
        Record {
            scope: Default::default(),
            ..record("no-scope", Some("1"))
        },
    ];
    let recall = TurnRecallEvidence {
        status: WorkspaceRecallStatus::Returned,
        retained: vec![true, true, true, false, true, true],
        updated_notices: vec![MemoryRecordRef {
            id: "good".into(),
            revision: Some("1".into()),
        }],
        ..TurnRecallEvidence::default()
    };
    let snapshot = recall.snapshot(&recalled, MemoryMessageEvidence::Verified(0), 5, Some(1));
    assert_eq!(snapshot.records.len(), recalled.len());
    assert_eq!(snapshot.records[0].sent, Some(true));
    assert_eq!(snapshot.records[0].updated_notice, Some(true));
    assert!(
        snapshot.records[1..]
            .iter()
            .all(|record| { record.sent.is_none() && record.updated_notice.is_none() })
    );
}
