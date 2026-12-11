//! A controller reads workflow and agent definitions at every start; a
//! stored run keeps the definitions it started with.

use super::*;

/// A controller over the documented `documentation-review` workflow and its
/// `review` agent, read from `dir` at every call.
fn disk_controller(dir: &Path) -> Arc<Controller> {
    Controller::new(
        Arc::new(Store::open_in_memory()),
        DiskDefinitions::new(
            vec![dir.join(".otto/workflows")],
            vec![dir.join(".otto/agents")],
        ),
        Arc::new(FakeExecutor),
        workspace().into(),
        dir.join("transcripts"),
        RuntimeIdentity::default(),
        1,
    )
}

fn edit(path: &Path, from: &str, to: &str) {
    let text = std::fs::read_to_string(path).unwrap();
    assert!(
        text.contains(from),
        "{from:?} missing in {}",
        path.display()
    );
    std::fs::write(path, text.replace(from, to)).unwrap();
}

#[tokio::test]
async fn a_start_snapshots_the_definitions_on_disk_and_a_started_run_keeps_its_own() {
    let (dir, _) = crate::workflow::conversation_tests::fixture();
    let controller = disk_controller(dir.path());
    let before = controller
        .start("documentation-review", "scope")
        .await
        .expect("start before the edit");

    edit(
        &dir.path().join(".otto/workflows/documentation-review.toml"),
        "Report findings only.",
        "Report findings with severities.",
    );
    let agent = dir.path().join(".otto/agents/review/AGENT.md");
    edit(
        &agent,
        "write_policy: read_only",
        "write_policy: propose_only",
    );
    edit(&agent, "Read README.md first.", "Read CHANGELOG.md first.");
    std::fs::write(
        dir.path().join(".otto/workflows/added.toml"),
        "version = 1\n[[steps]]\nid = \"gate\"\nkind = \"approval\"\nprompt = \"Accept?\"\n",
    )
    .unwrap();

    let after = controller
        .start("documentation-review", "scope")
        .await
        .expect("start after the edit");
    let review = &after.definition.agents[0];
    assert!(
        after.definition.steps[0]
            .prompt
            .contains("Report findings with severities.")
    );
    assert_eq!(review.write_policy, SnapshotWritePolicy::ProposeOnly);
    assert!(review.body.contains("Read CHANGELOG.md first."));
    assert_ne!(after.definition.hash, before.definition.hash);

    let stored = controller.get(&before.id).unwrap();
    assert_eq!(stored.definition, before.definition);
    assert!(
        stored.definition.steps[0]
            .prompt
            .contains("Report findings only.")
    );
    assert_eq!(
        stored.definition.agents[0].write_policy,
        SnapshotWritePolicy::ReadOnly
    );
    assert!(
        stored.definition.agents[0]
            .body
            .contains("Read README.md first.")
    );

    assert!(controller.inspect("added").is_ok());
    controller
        .start("added", "")
        .await
        .expect("a definition added after the controller was built");
    controller.close().await;
}

#[test]
fn discovery_reports_agent_and_workflow_warnings_per_call() {
    let (dir, _) = crate::workflow::conversation_tests::fixture();
    let controller = disk_controller(dir.path());
    assert!(controller.catalog().diagnostics().is_empty());
    std::fs::create_dir_all(dir.path().join(".otto/agents/broken")).unwrap();
    std::fs::write(
        dir.path().join(".otto/agents/broken/AGENT.md"),
        "no frontmatter",
    )
    .unwrap();
    std::fs::write(dir.path().join(".otto/workflows/bad.toml"), "version = 2").unwrap();
    let catalog = controller.catalog();
    assert_eq!(
        catalog.diagnostics().len(),
        2,
        "{:?}",
        catalog.diagnostics()
    );
    assert!(catalog.diagnostics()[0].contains("broken"));
    assert!(catalog.diagnostics()[1].contains("bad.toml"));
    assert!(catalog.lookup("documentation-review").is_some());
}
