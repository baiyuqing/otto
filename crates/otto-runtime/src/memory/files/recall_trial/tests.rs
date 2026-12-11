use super::*;
use crate::memory::adapter::BuiltinAdapter;
use crate::memory::evidence::{self, Evidence, EvidenceProvenance};
use crate::memory::files::testsupport::{at, open_temp, sample_record};
use crate::memory::{BindOptions, Record, Service, decide_default_policy, recall_trial};
use otto_core::{agent::memory as agent, memory as port};
use port::MemoryService;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;
use tokio_util::sync::CancellationToken;

fn record(id: &str, scope: &Scope, key: &str, text: &str) -> Record {
    let mut row = sample_record(id, scope, key, text);
    row.revision = 1;
    row
}

fn write(store: &FileStore, row: &Record) {
    fs::write(
        store.root().join("records").join(format!("{}.md", row.id)),
        super::super::encode_record_file(row).unwrap(),
    )
    .unwrap();
}

fn anchor(row: &mut Record, id: &str, revision: u64) {
    evidence::bind(
        &mut row.metadata,
        &[Evidence::Record {
            id: id.into(),
            revision,
            provenance: EvidenceProvenance::User,
        }],
        "synthetic condition",
        false,
    )
    .unwrap();
}

#[derive(Debug, PartialEq, Eq)]
struct Fingerprint(PathBuf, u32, SystemTime, Option<Vec<u8>>);

fn tree(root: &Path) -> Vec<Fingerprint> {
    fn visit(root: &Path, path: &Path, rows: &mut Vec<Fingerprint>) {
        let meta = fs::metadata(path).unwrap();
        rows.push(Fingerprint(
            path.strip_prefix(root).unwrap().into(),
            meta.mode(),
            meta.modified().unwrap(),
            meta.is_file().then(|| fs::read(path).unwrap()),
        ));
        if meta.is_dir() {
            let mut children: Vec<_> = fs::read_dir(path)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            children.sort();
            for child in children {
                visit(root, &child, rows);
            }
        }
    }
    let mut rows = Vec::new();
    visit(root, root, &mut rows);
    rows
}

#[tokio::test]
async fn trial_matches_native_binding_and_secondary_adapter_without_touching_dirty_store() {
    let (_temp, store) = open_temp();
    let root = store.root().to_path_buf();
    let user = store.identity().unwrap().user_scope;
    let project = Scope::new(NAMESPACE_WORKSPACE, "synthetic-project");
    let mut replacement = record("replacement", &project, "tone", "workspace <tone>");
    replacement.revision = 3;
    write(&store, &replacement);
    write(&store, &record("base", &user, "tone", "user tone"));
    let mut long_standing = record(
        "standing-heavy",
        &user,
        "tall",
        "standing filler ".repeat(440).trim_end(),
    );
    long_standing.created_at = at(1);
    long_standing.updated_at = at(1);
    write(&store, &long_standing);
    let mut after_close = record("standing-smaller", &user, "small", "later standing");
    after_close.created_at = at(2);
    after_close.updated_at = at(2);
    write(&store, &after_close);
    let mut oversized = record(
        "oversized",
        &project,
        "",
        "oversized filler ".repeat(100).trim_end(),
    );
    oversized.updated_at = at(8);
    write(&store, &oversized);
    let mut heavy = record(
        "labels-heavy",
        &project,
        "",
        "labels stay out of rendered recall",
    );
    heavy.updated_at = at(6);
    heavy.labels = (0..12)
        .map(|i| format!("label-{i}-{}", "filler".repeat(4)))
        .collect();
    heavy
        .metadata
        .insert("fixture".into(), "metadata filler ".repeat(22));
    write(&store, &heavy);
    write(
        &store,
        &record("body-copy", &user, "", "labels stay out of rendered recall"),
    );
    let mut competing = heavy.clone();
    competing.id = "older-conflict".into();
    competing.key = "workspace-key".into();
    competing.updated_at = at(1);
    write(&store, &competing);
    heavy.key = competing.key;
    write(&store, &heavy);
    let mut expired = record("expired", &project, "", "old text");
    expired.expires_at = Some(at(3));
    write(&store, &expired);
    let mut stale = record("stale", &project, "", "stale conclusion");
    anchor(&mut stale, "replacement", 2);
    write(&store, &stale);
    let mut transitive = record("transitive", &project, "", "transitive conclusion");
    anchor(&mut transitive, "stale", 1);
    write(&store, &transitive);
    let mut unknown = record("unknown", &project, "", "unknown conclusion");
    anchor(&mut unknown, "missing", 1);
    write(&store, &unknown);
    fs::remove_file(root.join(".lock")).unwrap();
    let before = tree(&root);
    let budget = super::super::retrieve::record_cost(None, &heavy)
        + super::super::retrieve::record_cost(None, &unknown);
    let mut sampled = Vec::new();
    let report = run_with_observer(&root, 2, budget, at(10), |rows| {
        sampled.extend(rows.iter().map(|e| {
            (
                e.record.id.clone(),
                e.record.revision.to_string(),
                e.standing,
            )
        }));
    })
    .unwrap();
    assert_eq!(tree(&root), before);
    assert!(!root.join(".lock").exists());
    let json = serde_json::to_value(report).unwrap();
    let row = &json["workspaces"][0];
    assert_eq!(json["duplicate_active_key_records"], 1);
    assert_eq!(row["expired_records"], 1);
    assert_eq!(row["evidence_invalidated_records"], 2);
    assert_eq!(row["evidence_unknown_records"], 1);
    assert_eq!(row["workspace_replacements"], 1);
    assert_eq!(row["text_duplicates"], 1);
    // Project records stop at the first one that does not fit the budget
    // ("oversized" in file order), so no record is skipped individually.
    assert_eq!(row["current"]["native_oversized_examined"], 0, "{json}");
    assert_eq!(row["current"]["native_stopped_by_budget"], true, "{json}");
    assert_eq!(row["current"]["native_standing_budget_omitted"], 2);
    assert_eq!(row["all_fit"]["native"]["standing_records"], 3);
    assert_eq!(row["all_fit"]["native"]["plain_records"], 3);
    assert!(!json.to_string().contains("synthetic-project"));
    assert!(!json.to_string().contains("labels-heavy"));
    let service = Arc::new(Service::new(store, decide_default_policy));
    let scopes = vec![user.clone(), project.clone()];
    let binding = service
        .bind(BindOptions {
            scopes: scopes.clone(),
            default_write_scope: project,
            now: Some(|| at(10)),
            ..Default::default()
        })
        .unwrap();
    let cancel = CancellationToken::new();
    let actual = agent::MemoryRecall::recall(
        &binding,
        &agent::RecallRequest {
            query: "unrelated turn text".into(),
            limit: 2,
            token_budget: budget as i64,
        },
        &cancel,
    )
    .await
    .unwrap();
    let ids: Vec<_> = actual
        .records
        .iter()
        .map(|r| (r.id.clone(), r.revision.clone().unwrap(), r.standing))
        .collect();
    assert_eq!(ids, sampled);
    assert_eq!(
        ids.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(),
        ["replacement", "labels-heavy"]
    );
    assert_eq!(
        row["current"]["native"]["budget_tokens"],
        actual.used_tokens
    );
    let text = agent::render_memory_context(&actual.records, actual.project.as_ref());
    let expected =
        otto_core::agent::context_estimate::estimate_message(&otto_core::model::Message {
            role: otto_core::model::Role::User,
            blocks: vec![otto_core::model::Block::text(text)],
            ..Default::default()
        });
    assert_eq!(
        row["current"]["native"]["rendered_message_tokens"],
        expected
    );
    let scopes: Vec<_> = scopes
        .into_iter()
        .map(|scope| port::Scope {
            namespace: scope.namespace,
            id: scope.id,
        })
        .collect();
    let adapter = BuiltinAdapter::new(service).unwrap();
    let projected = adapter
        .recall(
            &port::RecallRequest {
                context: port::MemoryContext {
                    organization_id: None,
                    principal: "human".into(),
                    write_scope: Some(scopes[1].clone()),
                    scopes,
                    workspace_id: None,
                    session_id: None,
                    task_id: None,
                    origin: port::Origin::Human,
                },
                scope_filter: None,
                query: "unrelated turn text".into(),
                limit: 2,
                token_budget: budget,
            },
            &cancel,
        )
        .await
        .unwrap();
    let admitted: Vec<_> = projected
        .items
        .iter()
        .map(|item| item.reference.as_ref().unwrap().id.as_str())
        .collect();
    assert_eq!(admitted, ["replacement"]);
    assert_eq!(
        row["current"]["adapter"]["budget_tokens"],
        projected.used_tokens.unwrap()
    );
    assert_eq!(row["current"]["adapter"]["plain_records"], 0);
    assert_eq!(row["current"]["adapter"]["standing_records"], 1);
    let adapter_records: Vec<_> = actual
        .records
        .into_iter()
        .filter(|record| admitted.contains(&record.id.as_str()))
        .collect();
    let adapter_text = agent::render_memory_context(&adapter_records, None);
    assert_eq!(
        row["current"]["adapter"]["rendered_message_tokens"],
        otto_core::agent::context_estimate::estimate_message(&otto_core::model::Message {
            role: otto_core::model::Role::User,
            blocks: vec![otto_core::model::Block::text(adapter_text)],
            ..Default::default()
        })
    );
}

#[test]
fn trial_does_not_guess_past_rank_caps_or_create_missing_store() {
    let (temp, store) = open_temp();
    let missing = temp.path().join("missing-store");
    assert!(recall_trial(&missing, 3, 150).is_err());
    assert!(!missing.exists());
    assert!(recall_trial(store.root(), 0, 150).is_err());
    let project = Scope::new(NAMESPACE_WORKSPACE, "synthetic-project");
    for i in 0..260 {
        write(
            &store,
            &record(
                &format!("row-{i}"),
                &project,
                "",
                &format!("synthetic record {i}"),
            ),
        );
    }
    let json = serde_json::to_value(run(store.root(), 1, 150, at(10)).unwrap()).unwrap();
    let row = &json["workspaces"][0];
    assert_eq!(row["candidates_truncated"], true);
    assert!(row["workspace_replacements"].is_null());
    assert!(row["text_duplicates"].is_null());
    // Every effective workspace record is a project record: neither the rank
    // cap nor the result limit bounds them.
    assert_eq!(row["all_fit"]["native"]["plain_records"], 260);
    assert_eq!(row["current"]["native_stopped_by_limit"], false);
    assert_eq!(row["current"]["native_stopped_by_budget"], true);
    let budget = super::super::retrieve::record_cost(
        None,
        &record("row-260", &project, "", "synthetic record 260"),
    );
    let json = serde_json::to_value(run(store.root(), 64, budget, at(10)).unwrap()).unwrap();
    assert_eq!(
        json["workspaces"][0]["current"]["native_stopped_by_budget"], true,
        "{json}"
    );
}

#[test]
fn trial_ignores_linked_files_and_marks_incomplete_reason_counts() {
    let (_temp, store) = open_temp();
    let project = Scope::new(NAMESPACE_WORKSPACE, "synthetic-project");
    write(&store, &record("visible", &project, "", "synthetic record"));
    let directory = store.root().join("records");
    std::os::unix::fs::symlink("visible.md", directory.join("link.md")).unwrap();
    fs::write(
        directory.join("oversized-file.md"),
        vec![b'x'; FILE_BYTES as usize + 1],
    )
    .unwrap();
    let json = serde_json::to_value(run(store.root(), 3, 150, at(10)).unwrap()).unwrap();
    let row = &json["workspaces"][0];
    assert_eq!(json["unreadable_record_files"], 2);
    assert_eq!(row["all_fit"]["native"]["plain_records"], 1);
    assert!(row["text_duplicates"].is_null());
}
