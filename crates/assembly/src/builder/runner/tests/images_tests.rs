//! Image turns of a scripted runner: the preflight check of the
//! attachments and the one-image and several-image run entry points.

use super::*;
use otto_core::model::{BlockType, Role};
use otto_turn_limits::budget::BudgetPolicy;

/// The PNG signature, which the typed image check accepts.
fn png() -> Block {
    Block::image("iVBORw0KGgo=", "image/png")
}

#[test]
fn a_typed_png_passes_the_image_check_of_an_openai_compatible_runner() {
    let runner = scripted(&answering("unused"));
    assert!(runner.validate_images(&[]).is_ok());
    let result = runner.validate_images(&[png()]);
    assert!(result.is_ok(), "{result:?}");
}

#[test]
fn a_text_block_attachment_is_refused_with_the_documented_message() {
    let runner = scripted(&answering("unused"));
    let error = runner
        .validate_images(&[Block::text("not an image")])
        .expect_err("a text block is not an image");
    assert_eq!(
        error.to_string(),
        "Attachment must be a typed image block; remove it and attach an image again."
    );
}

/// The user message of an image turn holds the text and then each image.
fn user_blocks(runner: &Runner) -> Vec<(BlockType, String)> {
    runner
        .session()
        .messages()
        .into_iter()
        .find(|message| message.role == Role::User)
        .expect("user message")
        .blocks
        .into_iter()
        .map(|block| {
            let detail = if block.block_type == BlockType::Image {
                block.mime_type.clone()
            } else {
                block.text.clone()
            };
            (block.block_type, detail)
        })
        .collect()
}

#[tokio::test]
async fn a_one_image_turn_sends_and_records_the_image_with_the_text() {
    let provider = answering("a small square");
    let runner = scripted(&provider);
    let mut sink = |_| {};
    runner
        .run_with_image_system_context(
            "describe this",
            png(),
            "",
            BudgetScope::Fresh(BudgetPolicy::default()),
            &mut sink,
            &CancellationToken::new(),
        )
        .await
        .expect("image turn");

    assert_eq!(
        user_blocks(&runner),
        vec![
            (BlockType::Text, "describe this".to_string()),
            (BlockType::Image, "image/png".to_string()),
        ]
    );
    assert_eq!(texts(&runner, Role::Assistant), vec!["a small square"]);
    assert_eq!(provider.requests().len(), 1);
}

#[tokio::test]
async fn a_several_image_turn_sends_and_records_every_image() {
    let provider = answering("two squares");
    let runner = scripted(&provider);
    let mut sink = |_| {};
    runner
        .run_with_images_system_context(
            "compare these",
            vec![png(), png()],
            "",
            BudgetScope::Fresh(BudgetPolicy::default()),
            &mut sink,
            &CancellationToken::new(),
        )
        .await
        .expect("image turn");

    assert_eq!(
        user_blocks(&runner),
        vec![
            (BlockType::Text, "compare these".to_string()),
            (BlockType::Image, "image/png".to_string()),
            (BlockType::Image, "image/png".to_string()),
        ]
    );
    assert_eq!(texts(&runner, Role::Assistant), vec!["two squares"]);
}

#[tokio::test]
async fn an_image_turn_with_a_text_attachment_is_refused_before_the_provider() {
    let provider = answering("never sent");
    let runner = scripted(&provider);
    let mut sink = |_| {};
    let result = runner
        .run_with_image_system_context(
            "describe this",
            Block::text("not an image"),
            "",
            BudgetScope::Fresh(BudgetPolicy::default()),
            &mut sink,
            &CancellationToken::new(),
        )
        .await;

    let error = result.expect_err("a text block is not an image");
    assert_eq!(
        error.to_string(),
        "Attachment must be a typed image block; remove it and attach an image again."
    );
    assert!(provider.requests().is_empty());
    assert!(runner.session().messages().is_empty());
}
