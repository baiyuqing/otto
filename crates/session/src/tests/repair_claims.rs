//! Open-time repair of a dangling tool call with an operation record, and the
//! rule that only a revision-checked local compaction may carry claims.

use super::*;
use otto_transcript::Session;
use otto_transcript::recall::{Claim, ClaimKind, SourceRef};

/// The text `Store::repair_dangling_tool_calls` gives the synthetic result of
/// a call whose operation record exists (`OPERATION_RESULT_UNAVAILABLE_TEXT`).
const UNAVAILABLE_TEXT: &str = "tool result unavailable after prior session interruption; \
the durable operation outcome is recorded in session history";

/// A closed session whose last message is tool call `call-1` with an attempt
/// record and no result.
fn dangling_call_session(temp: &TempDir) -> String {
    let (store, _) = new_store(temp);
    store.append_message(&user("run it")).expect("append");
    store
        .append_message(&tool_call("call-1", "bash"))
        .expect("append call");
    store
        .append_operation_fact(OperationFact::attempt(
            operation_id("op-1"),
            1,
            "call-1",
            "bash",
        ))
        .expect("append attempt");
    let path = store.path();
    store.close().expect("close");
    path
}

#[test]
fn the_synthetic_result_of_a_recorded_operation_states_that_its_result_is_unavailable() {
    let temp = TempDir::new();
    let path = dangling_call_session(&temp);
    let (store, _) = Store::open(&path).expect("repair");
    let messages = store.messages();
    let result = messages.last().expect("synthetic result");
    assert_eq!(result.role, Role::Tool);
    assert_eq!(result.blocks.len(), 1);
    let block = &result.blocks[0];
    assert_eq!(block.block_type, BlockType::ToolResult);
    assert_eq!(block.text, UNAVAILABLE_TEXT);
    assert_eq!(block.tool_call_id, "call-1");
    assert!(block.is_error);
    store.close().expect("close");
}

#[test]
fn a_failed_write_of_the_terminal_fact_fails_the_open() {
    let temp = TempDir::new();
    let path = dangling_call_session(&temp);
    let before = fs::read(&path).expect("read");
    let plan = FaultPlan::new(vec![
        Rule::new(
            FileOp::Write,
            Trigger::FromNth(1),
            Fault::Before(FaultError::Os(libc::EIO)),
        )
        .filter(Filter::NameContains(".jsonl")),
    ]);
    let driver = FaultyFileDriver::new(Arc::new(PosixDriver), Arc::clone(&plan));
    let error = Prepared::prepare_with_driver(Path::new(&path), None, Arc::new(driver))
        .expect("prepare reads only")
        .activate()
        .map(|_| ())
        .expect_err("the terminal fact cannot be written");
    assert!(
        error
            .to_string()
            .contains(r#"repair operation for dangling tool call "call-1""#),
        "{error}"
    );
    assert_eq!(fs::read(&path).expect("read"), before);
    plan.assert_all_fired();
}

fn visible_claim(store: &Store, entry: &str) -> Claim {
    Claim {
        text: "the first message was recorded".into(),
        scope: "test".into(),
        kind: ClaimKind::UserStatement,
        refs: vec![SourceRef::for_entry(&store.header().id, entry)],
        supersedes: vec![],
    }
}

#[test]
fn a_compaction_with_claims_needs_the_source_revision() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    store.append_message(&user("claim source")).expect("append");
    store.append_message(&user("kept")).expect("append");
    let path = store.path();
    let source = message_entry_id(&path, 1);
    let kept = message_entry_id(&path, 2);
    let mut claimed = checkpoint(&kept);
    claimed.details.claims.push(visible_claim(&store, &source));
    let before = fs::read(&path).expect("read");

    let error = store
        .append_compaction(&claimed)
        .expect_err("claims without a revision");
    assert!(
        error
            .to_string()
            .contains("local compaction claim source is unavailable"),
        "{error}"
    );
    assert_eq!(fs::read(&path).expect("read"), before);
    assert!(store.latest_compaction().is_none());

    let revision = store.local_compaction_revision().expect("revision");
    let metadata = store
        .append_compaction_at(&claimed, Some(&revision))
        .expect("claims with the current revision");
    assert_eq!(metadata.details.claims, claimed.details.claims);
    store.close().expect("close");
}
