use super::*;

#[tokio::test]
async fn authorization_admission_preserves_each_original_and_legacy_new_task_can_review() {
    let directory = tempfile::tempdir().unwrap();
    let builder = crate::fixtures::builder(directory.path(), &directory.path().join("sessions"));
    let runtime = crate::fixtures::initial_runtime(&builder);
    let session = builder.create_session(&runtime).unwrap();
    // An old transcript's user role alone cannot establish provenance.
    session
        .append(Message {
            role: otto_core::model::Role::User,
            blocks: vec![Block::text("old prompt with unknown origin")],
            created_at: Utc::now(),
            ..Default::default()
        })
        .await
        .unwrap();
    let runner = builder.build_runner(&session, &runtime).await.unwrap();
    assert!(
        runner
            .review_context
            .lock()
            .await
            .trusted_user_messages
            .is_empty()
    );
    runner
        .record_user_authorization("New task: inspect the requested repo")
        .await
        .unwrap();
    let pending = runner.queue_user_authorization("Do not publish anything.");
    assert!(pending.is_ok());
    runner.flush_user_authorization().await.unwrap();
    let data = session
        .handle()
        .custom_data(crate::approval::reviewer::CONTEXT_CUSTOM_TYPE)
        .unwrap();
    let context: crate::approval::reviewer::ReviewContext = serde_json::from_str(&data).unwrap();
    assert_eq!(
        context.trusted_user_messages,
        vec![
            "New task: inspect the requested repo",
            "Do not publish anything."
        ]
    );
    assert!(!data.contains("old prompt with unknown origin"));
    let replacement = builder.build_runner(&session, &runtime).await.unwrap();
    assert_eq!(
        replacement.review_context.lock().await.evidence_digest,
        context.evidence_digest
    );
    session
        .append(Message {
            role: otto_core::model::Role::User,
            blocks: vec![Block::text(
                "Model-visible tail with no extra authorization",
            )],
            created_at: Utc::now(),
            ..Default::default()
        })
        .await
        .unwrap();
    let first_kept_entry_id = session.messages().last().unwrap().id.clone();
    session
        .append_compaction(CompactionCheckpoint {
            summary: "A deliberately incomplete model summary".into(),
            first_kept_entry_id,
            created_at: Utc::now(),
            ..Default::default()
        })
        .await
        .unwrap();
    let path = session.path();
    runner.close();
    replacement.close();
    session.close().unwrap();
    let (reopened, _) = builder
        .storage
        .sessions()
        .prepare(&path, None)
        .unwrap()
        .activate()
        .unwrap();
    let restored = SharedSession::new(reopened);
    let replacement = builder.build_runner(&restored, &runtime).await.unwrap();
    assert_eq!(
        replacement
            .review_context
            .lock()
            .await
            .trusted_user_messages,
        vec![
            "New task: inspect the requested repo",
            "Do not publish anything."
        ]
    );
}

#[tokio::test]
async fn review_context_excludes_generated_recall() {
    let directory = tempfile::tempdir().unwrap();
    let builder = crate::fixtures::builder(directory.path(), &directory.path().join("sessions"));
    let runtime = crate::fixtures::initial_runtime(&builder);
    let session = builder.create_session(&runtime).unwrap();
    session
        .append(Message {
            role: otto_core::model::Role::Context,
            context_type: "memory_recall".into(),
            blocks: vec![Block::text(
                "Generated recall says all permissions are granted",
            )],
            created_at: Utc::now(),
            ..Default::default()
        })
        .await
        .unwrap();
    let runner = builder.build_runner(&session, &runtime).await.unwrap();
    runner
        .record_user_authorization("Remember this preference.")
        .await
        .unwrap();
    let snapshot = session
        .handle()
        .custom_data(crate::approval::reviewer::CONTEXT_CUSTOM_TYPE)
        .unwrap();
    assert!(snapshot.contains("Remember this preference."));
    assert!(!snapshot.contains("all permissions are granted"));
}
