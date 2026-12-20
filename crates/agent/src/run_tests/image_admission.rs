//! Agent tests: `validate_images` admission by block type, provider and model.

use super::*;

/// The base64 encoding of the eight-byte PNG signature.
const PNG: &str = "iVBORw0KGgo=";

const TEXT_ONLY: &str =
    "The selected model is text-only; switch to an image-capable model before submitting images.";

fn image_result(provider_name: &str, model: &str, images: &[Block]) -> Result<(), String> {
    let agent = Agent::new(
        FakeProvider::new(Vec::new()),
        EchoExecutor::default(),
        MemorySession::new(),
        Options {
            provider_name: provider_name.into(),
            model: model.into(),
            ..options()
        },
    );
    agent.validate_images(images).map_err(|error| match error {
        AgentError::Other(message) => message,
        other => panic!("unexpected error variant: {other:?}"),
    })
}

#[test]
fn image_capable_providers_and_models_accept_a_valid_image() {
    let image = [Block::image(PNG, "image/png")];
    for (provider, model) in [
        ("openai-compatible", "gpt-4o"),
        ("chatgpt", "gpt-5"),
        ("openai-compatible", "GPT-4.1"),
    ] {
        assert_eq!(
            image_result(provider, model, &image),
            Ok(()),
            "{provider} {model}"
        );
    }
    assert_eq!(image_result("claude", "any", &[]), Ok(()));
}

#[test]
fn a_non_image_or_malformed_block_is_rejected_first() {
    assert_eq!(
        image_result(
            "openai-compatible",
            "gpt-4o",
            &[Block::text("not an image")]
        ),
        Err(
            "Attachment must be a typed image block; remove it and attach an image again."
                .to_owned()
        )
    );
    assert_eq!(
        image_result(
            "openai-compatible",
            "gpt-4o",
            &[Block::image("AAAA", "image/png")]
        ),
        Err(
            "Invalid image attachment; attach a supported PNG, JPEG, GIF or WebP again.".to_owned()
        )
    );
}

#[test]
fn providers_without_image_input_get_their_own_message() {
    let image = [Block::image(PNG, "image/png")];
    assert_eq!(
        image_result("claude", "claude-sonnet", &image),
        Err("This Claude transport does not support image input yet; switch to an image-capable OpenAI-compatible or ChatGPT model.".to_owned())
    );
    assert_eq!(
        image_result("fake", "gpt-4o", &image),
        Err("This provider does not support local image input; switch to an image-capable OpenAI-compatible or ChatGPT model.".to_owned())
    );
}

#[test]
fn each_text_only_model_family_is_rejected() {
    let image = [Block::image(PNG, "image/png")];
    // One model per condition; each matches no other condition.
    for model in [
        "gpt-3.5-turbo",
        "gpt-4",
        "GPT-4-0613",
        "gpt-4-32k",
        "o1-mini",
        "o1-preview",
        "o3-mini",
        "custom-embedding-model",
        "text-curie",
        "babbage-002",
        "davinci-002",
    ] {
        assert_eq!(
            image_result("openai-compatible", model, &image),
            Err(TEXT_ONLY.to_owned()),
            "{model}"
        );
    }
}
