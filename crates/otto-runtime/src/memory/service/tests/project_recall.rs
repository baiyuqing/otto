//! Tests for recall of the workspace scope as the project's `MEMORY.md`.

use super::*;
use crate::memory::files::testsupport::{at, sample_record};

struct Fixture {
    _directory: tempfile::TempDir,
    store: Arc<crate::memory::files::FileStore>,
    binding: Binding,
    workspace: Scope,
}

fn fixture() -> Fixture {
    let (directory, store) = open_temp();
    let store = Arc::new(store);
    let service = Arc::new(Service::from_store(store.clone(), decide_default_policy));
    let workspace = Scope::new(NAMESPACE_WORKSPACE, "workspace-1");
    let binding = service
        .bind(BindOptions {
            scopes: vec![user_scope(), workspace.clone()],
            default_write_scope: workspace.clone(),
            ..BindOptions::default()
        })
        .expect("bind");
    Fixture {
        _directory: directory,
        store,
        binding,
        workspace,
    }
}

impl Fixture {
    fn put(&self, scope: &Scope, id: &str, label: &str, text: &str, created: u32) -> Record {
        let mut record = sample_record(id, scope, id, text);
        record.kind = "fact".into();
        record.labels = if label.is_empty() {
            Vec::new()
        } else {
            vec![label.into()]
        };
        record.created_at = at(created);
        record.updated_at = at(created);
        self.store
            .upsert(&UpsertRequest {
                record,
                expected_revision: None,
            })
            .expect("write")
    }

    fn file(&self) -> String {
        let path = self.store.root().join("workspaces/workspace-1/MEMORY.md");
        std::fs::read_to_string(path).expect("MEMORY.md")
    }

    async fn recall(&self, limit: i64, token_budget: i64) -> core_memory::RecallResult {
        core_memory::MemoryRecall::recall(
            &self.binding,
            &core_memory::RecallRequest {
                query: "unrelated".into(),
                limit,
                token_budget,
            },
            &CancellationToken::new(),
        )
        .await
        .expect("recall")
    }
}

fn project_ids(result: &core_memory::RecallResult) -> Vec<&str> {
    result
        .records
        .iter()
        .filter(|r| r.scope.namespace == NAMESPACE_WORKSPACE)
        .map(|r| r.id.as_str())
        .collect()
}

// Fails if the file and the recalled text are produced by different code or
// from different record sets, or if the order is not topic, created_at, id.
#[tokio::test]
async fn the_file_is_the_project_text_sent_to_the_model() {
    let f = fixture();
    f.put(&f.workspace, "w-late", "zeta", "Zeta topic | note", 1);
    f.put(&f.workspace, "w-b", "alpha", "Second *alpha*", 5);
    f.put(&f.workspace, "w-a", "alpha", "First alpha", 5);
    f.put(&f.workspace, "w-none", "", "No label, kind fact", 9);

    let result = f.recall(10, 8000).await;
    assert_eq!(project_ids(&result), ["w-a", "w-b", "w-none", "w-late"]);
    let project = result.project.clone().expect("project index");
    assert_eq!(
        project.path,
        "~/.otto/memory/workspaces/workspace-1/MEMORY.md"
    );
    assert_eq!(project.omitted, 0);
    let file = f.file();
    assert!(file.contains("- Second \\*alpha\\* (w-b)\n"), "{file}");
    assert!(
        !file.contains("Source:") && !file.contains("[record]"),
        "{file}"
    );
    let sent = core_memory::render_memory_context(&result.records, result.project.as_ref());
    assert!(
        sent.contains(&format!(
            "<project_memory path=\"{}\">\n{file}</project_memory>\n",
            project.path
        )),
        "{sent}"
    );
}

// Fails if `limit` bounds project records, or stops bounding user records.
#[tokio::test]
async fn limit_bounds_user_records_and_not_project_records() {
    let f = fixture();
    for i in 0..15 {
        f.put(
            &f.workspace,
            &format!("w-{i:02}"),
            "build",
            &format!("project fact {i}"),
            i,
        );
        f.put(
            &user_scope(),
            &format!("u-{i:02}"),
            "",
            &format!("user fact {i}"),
            i,
        );
    }
    let result = f.recall(3, 8000).await;
    assert_eq!(project_ids(&result).len(), 15);
    let users = result
        .records
        .iter()
        .filter(|r| r.scope.namespace == NAMESPACE_USER && !r.standing)
        .count();
    assert_eq!(users, 3);
}

// Fails if `updated_at` takes part in the order.
#[tokio::test]
async fn rewriting_a_record_does_not_move_it() {
    let f = fixture();
    let first = f.put(&f.workspace, "w-1", "build", "one", 1);
    f.put(&f.workspace, "w-2", "build", "two", 2);
    f.put(&f.workspace, "w-3", "build", "three", 3);
    let before = f.file();
    let mut rewritten = first.clone();
    rewritten.text = "one, rewritten".into();
    rewritten.updated_at = at(50);
    f.store
        .upsert(&UpsertRequest {
            record: rewritten,
            expected_revision: Some(first.revision),
        })
        .expect("rewrite");
    assert_eq!(
        f.file(),
        before.replace("- one (w-1)", "- one, rewritten (w-1)")
    );
    let result = f.recall(10, 8000).await;
    assert_eq!(project_ids(&result), ["w-1", "w-2", "w-3"]);
}

// Fails if the sent text is not a record-boundary prefix of the file, if the
// omitted count is wrong, or if an omitted record is still recalled.
#[tokio::test]
async fn over_budget_the_sent_text_is_a_prefix_of_the_file_with_a_notice() {
    let f = fixture();
    let mut costs = Vec::new();
    for (i, id) in ["w-1", "w-2", "w-3", "w-4"].into_iter().enumerate() {
        let record = f.put(&f.workspace, id, "build", &format!("fact {i}"), i as u32);
        costs.push(crate::memory::files::record_cost(None, &record));
    }
    let result = f.recall(10, (costs[0] + costs[1]) as i64).await;
    assert_eq!(project_ids(&result), ["w-1", "w-2"]);
    let project = result.project.clone().expect("project index");
    assert_eq!(project.omitted, 2);
    let sent = core_memory::render_memory_context(&result.records, result.project.as_ref());
    let file = f.file();
    let body = sent
        .split_once(">\n")
        .and_then(|(_, rest)| rest.split_once("</project_memory>\n"))
        .map(|(body, _)| body)
        .expect("project block");
    assert!(file.starts_with(body), "{body}");
    assert!(body.ends_with("- fact 1 (w-2)\n"));
    assert!(file.contains("- fact 2 (w-3)\n"));
    assert!(sent.ends_with("Project records not sent because of the recall token budget: 2.\n"));
}

// Fails if user records are not limited to the tokens left after the project
// records.
#[tokio::test]
async fn user_records_get_the_tokens_left_after_the_project_records() {
    let f = fixture();
    let project = f.put(&f.workspace, "w-1", "build", "project fact", 1);
    let user = f.put(&user_scope(), "u-1", "", "user fact", 1);
    let project_cost = crate::memory::files::record_cost(None, &project) as i64;
    let user_cost = crate::memory::files::record_cost(None, &user) as i64;
    let tight = f.recall(10, project_cost + user_cost - 1).await;
    assert_eq!(project_ids(&tight), ["w-1"]);
    assert!(tight.records.iter().all(|r| r.id != "u-1"));
    let roomy = f.recall(10, project_cost + user_cost).await;
    assert!(roomy.records.iter().any(|r| r.id == "u-1"));
}

fn standing_override(f: &Fixture, project_label: &str, project_text: &str) {
    // A standing user preference and a workspace record with the same kind and
    // key. The workspace record replaces the user one.
    for (scope, id) in [(&user_scope(), "base"), (&f.workspace, "override")] {
        let mut record = sample_record(id, scope, "tone", &format!("{id} tone"));
        record.created_at = at(5);
        record.updated_at = at(5);
        f.store
            .upsert(&UpsertRequest {
                record,
                expected_revision: None,
            })
            .expect("write");
    }
    f.put(&f.workspace, "w-other", project_label, project_text, 1);
}

// Fails if the override record is demoted from standing, is returned twice, or
// is missing from the file text.
#[tokio::test]
async fn a_workspace_override_of_a_standing_record_is_standing_and_in_the_project_text() {
    let f = fixture();
    standing_override(&f, "alpha", "other project fact");
    let result = f.recall(10, 8000).await;
    let ids: Vec<&str> = result.records.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids.iter().filter(|id| **id == "override").count(), 1);
    assert!(!ids.contains(&"base"));
    let record = result.records.iter().find(|r| r.id == "override").unwrap();
    assert!(record.standing && record.in_project_file);
    let sent = core_memory::render_memory_context(&result.records, result.project.as_ref());
    let standing_block = sent
        .split(core_memory::STANDING_CONTEXT_PREAMBLE)
        .nth(1)
        .unwrap();
    assert!(standing_block.contains("<memory id=\"override\""), "{sent}");
    assert!(
        sent.contains(&format!("{}</project_memory>", f.file())),
        "{sent}"
    );
    assert!(f.file().contains("- override tone (override)\n"));
}

// Fails if an override cut from the project text by the budget is no longer
// returned as standing, or is flagged as in the project text.
#[tokio::test]
async fn an_override_cut_by_the_project_budget_is_still_standing() {
    let f = fixture();
    // "alpha" sorts before the override's topic and does not fit the budget,
    // so the project text is empty.
    standing_override(&f, "alpha", "large project fact ".repeat(40).trim_end());
    let result = f.recall(10, 20).await;
    let record = result
        .records
        .iter()
        .find(|r| r.id == "override")
        .expect("returned");
    assert!(record.standing && !record.in_project_file);
    assert_eq!(project_ids(&result), ["override"]);
    assert_eq!(result.project.as_ref().unwrap().omitted, 2);
    let sent = core_memory::render_memory_context(&result.records, result.project.as_ref());
    assert!(sent.contains("<memory id=\"override\""), "{sent}");
    assert!(!sent.contains("- override tone (override)"), "{sent}");
}
