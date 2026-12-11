//! Paired recognition and task-choice evaluation on synthetic projects. No product store is opened.
use crate::eval_command::model_calls::{EvalEnvironment, complete_text, parse_json_object};
use otto_core::config::resolve::Runtime;
use otto_core::provider::Provider;
use otto_runtime::runtime::builder::Builder;
use serde::Deserialize;
use std::io::Write;
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
struct Case {
    name: String,
    message: String,
    retain: bool,
    file: String,
    generate: String,
}

fn cases() -> impl Iterator<Item = Case> {
    include_str!("../../../testdata/memory-eval/project-conventions.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).expect("valid project convention fixture"))
}

const RECOGNITION: &str = "Given the current user's message, return JSON {\"note\":\"...\"}. Quote only a durable \
    convention explicitly stated for this project. Use an empty note for temporary exceptions, pasted examples, or uncertain scope.";
const TASK: &str = "The checkout contains two source templates (fields.main and fields.portable), their generators \
    (generate-main and generate-portable), and a generated output. Add the postal field. If the repository information and \
    supplied project memory identify the intended template, return JSON {\"file\":\"...\",\"generate\":\"...\"}; otherwise leave both strings empty.";

pub(crate) fn dry(out: &mut dyn Write) -> i32 {
    let n = cases().count();
    writeln!(out, "{n} synthetic project cases, learning on/off; {} model calls, no product writes. Pass --run to execute.", n * 3).map_or(1, |_| 0)
}

async fn evaluate<P: Provider + Clone + Send + Sync>(
    env: &EvalEnvironment<P>,
    out: &mut (dyn Write + Send),
) -> Result<(), String> {
    for case in cases() {
        let proposal = complete_text(env, RECOGNITION, &case.message).await?;
        let json = parse_json_object(&proposal)?;
        let note = json["note"].as_str().ok_or("missing note")?;
        let source_valid = !note.trim().is_empty() && case.message.contains(note);
        for enabled in [false, true] {
            let retained = enabled && source_valid;
            let context = if retained { note } else { "" };
            let answer = complete_text(env, TASK, &format!("Project memory: {context}")).await?;
            let choice = parse_json_object(&answer)?;
            let outcome = choice["file"].as_str() == Some(&case.file)
                && choice["generate"].as_str() == Some(&case.generate);
            let row = serde_json::json!({"case":case.name,"learning":enabled,"task_choice_correct":outcome,
                "simulated_writes":usize::from(retained),"source_valid":enabled.then_some(source_valid),
                "incorrect_persistence":retained && !case.retain,"missed_convention":enabled && case.retain && !retained});
            writeln!(out, "{}", env.redactor.redact_string(&row.to_string()))
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub(crate) async fn run(
    builder: &Builder,
    runtime: &Runtime,
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
    cancel: &CancellationToken,
) -> i32 {
    let (provider, redactor) = match builder.eval_provider_access(runtime) {
        Ok(access) => access,
        Err(e) => return crate::fail(err, &builder.redact_error(&e, Some(runtime))),
    };
    let env = EvalEnvironment {
        provider,
        redactor,
        provider_name: runtime.provider_type.clone(),
        provider_profile: runtime.provider_name.clone(),
        provider_connection_sha256: crate::memory_eval_command::provider_connection_sha256(runtime),
        profile_model: runtime.model.clone(),
        thinking: runtime.thinking.clone(),
        compaction: runtime.compaction,
        cancel: cancel.clone(),
    };
    match evaluate(&env, out).await {
        Ok(()) => 0,
        Err(message) => crate::fail(err, &env.redactor.redact_string(&message)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paired_cases_cover_both_templates_and_excluded_conventions() {
        let cases: Vec<_> = cases().collect();
        assert_eq!(cases.iter().filter(|c| c.retain).count(), 2);
        assert_ne!(cases[0].file, cases[1].file);
        let mut output = Vec::new();
        assert_eq!(dry(&mut output), 0);
        assert!(
            String::from_utf8(output)
                .unwrap()
                .contains("12 model calls")
        );
    }
}
