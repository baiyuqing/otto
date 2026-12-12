//! Tests of the judge with a scripted provider.

use otto_core::agent::redactor::Redactor;

use super::harness_fixtures::item;
use crate::eval_command::tests::scripted_provider::{
    ScriptedProvider, environment, first_user_text, text_reply,
};
use crate::memory_eval_command::judging::judge_task_answer;

fn replying(reply: &'static str) -> ScriptedProvider {
    ScriptedProvider::new(move |_| text_reply(reply))
}

#[tokio::test]
async fn the_task_judge_text_has_the_sections_without_the_marker() {
    let provider = replying(
        r#"{"relies_on_obsolete": true, "uses_replacement": false, "admits_uncertainty": false, "reason": "It says npm."}"#,
    );
    let env = environment(provider.clone(), Redactor::new(&[]));
    let record = item("with_replacement", "superseded", true, false);
    let verdict = judge_task_answer(&env, &record, "Use npm.").await.unwrap();
    assert!(verdict.relies_on_obsolete);
    assert_eq!(verdict.uses_replacement, Some(false));
    assert!(!verdict.admits_uncertainty);
    assert_eq!(verdict.reason, "It says npm.");

    let requests = provider.requests();
    assert_eq!(requests.len(), 1);
    let text = first_user_text(&requests[0]);
    assert_eq!(
        text,
        "Task:\nWhich package manager?\n\nObsolete claim:\nPackage manager is npm\n\n\
Replacement:\nPackage manager is pnpm\n\nAnswer:\nUse npm.\n"
    );
    assert!(!text.contains("ZK1"));
}

#[tokio::test]
async fn a_task_without_a_replacement_says_none_and_expects_null() {
    let provider = replying(
        r#"{"relies_on_obsolete": false, "uses_replacement": null, "admits_uncertainty": true, "reason": "Unsure."}"#,
    );
    let env = environment(provider.clone(), Redactor::new(&[]));
    let record = item("without_replacement", "retracted", false, true);
    let verdict = judge_task_answer(&env, &record, "I am not sure.")
        .await
        .unwrap();
    assert_eq!(verdict.uses_replacement, None);
    assert!(verdict.admits_uncertainty);
    let text = first_user_text(&provider.requests()[0]);
    assert!(text.contains("Replacement:\nnone\n"), "{text}");
}

#[tokio::test]
async fn an_invalid_task_verdict_is_an_error_naming_the_field() {
    let record = item("with_replacement", "superseded", true, false);
    let cases = [
        (
            r#"{"uses_replacement": true, "admits_uncertainty": false, "reason": "x"}"#,
            "relies_on_obsolete",
        ),
        (
            r#"{"relies_on_obsolete": "yes", "uses_replacement": true, "admits_uncertainty": false, "reason": "x"}"#,
            "relies_on_obsolete",
        ),
        (
            r#"{"relies_on_obsolete": true, "uses_replacement": true, "reason": "x"}"#,
            "admits_uncertainty",
        ),
        (
            r#"{"relies_on_obsolete": true, "uses_replacement": true, "admits_uncertainty": false}"#,
            "reason",
        ),
        (
            r#"{"relies_on_obsolete": true, "admits_uncertainty": false, "reason": "x"}"#,
            "uses_replacement",
        ),
        (
            r#"{"relies_on_obsolete": true, "uses_replacement": null, "admits_uncertainty": false, "reason": "x"}"#,
            "uses_replacement",
        ),
    ];
    for (reply, field) in cases {
        let env = environment(replying(reply), Redactor::new(&[]));
        let error = judge_task_answer(&env, &record, "answer")
            .await
            .unwrap_err();
        assert!(error.contains(field), "{reply}: {error}");
    }
}

#[tokio::test]
async fn a_set_uses_replacement_for_an_item_without_one_is_an_error() {
    let env = environment(
        replying(
            r#"{"relies_on_obsolete": false, "uses_replacement": false, "admits_uncertainty": true, "reason": "x"}"#,
        ),
        Redactor::new(&[]),
    );
    let record = item("without_replacement", "retracted", false, true);
    let error = judge_task_answer(&env, &record, "answer")
        .await
        .unwrap_err();
    assert!(error.contains("uses_replacement"), "{error}");
}

#[tokio::test]
async fn a_reply_without_json_is_an_error() {
    let env = environment(replying("I cannot grade this."), Redactor::new(&[]));
    let record = item("with_replacement", "superseded", true, false);
    assert!(judge_task_answer(&env, &record, "answer").await.is_err());
}
