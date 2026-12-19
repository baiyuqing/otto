use super::*;

const INCONSISTENT: ValidationError =
    ValidationError("operation disposition and stop reason are inconsistent");

#[test]
fn operation_id_displays_its_wire_value() {
    let id = OperationId::new("call:1.a_b-2").expect("valid operation id");
    assert_eq!(id.to_string(), "call:1.a_b-2");
}

#[test]
fn deadline_stop_reason_requires_the_deadline_disposition() {
    let outcome = |disposition| OperationOutcome {
        disposition,
        effect_certainty: EffectCertainty::Unknown,
        stop_reason: Some(OperationStopReason::Deadline),
    };
    assert_eq!(
        outcome(OperationDisposition::DeadlineExceeded).validate(),
        Ok(())
    );
    assert_eq!(
        outcome(OperationDisposition::Cancelled).validate(),
        Err(INCONSISTENT)
    );
}

#[test]
fn tool_result_metadata_is_validated_as_an_outcome() {
    let metadata = |disposition, stop_reason| ToolResultMetadata {
        operation_id: None,
        disposition,
        effect_certainty: EffectCertainty::Unknown,
        stop_reason,
    };
    assert_eq!(
        metadata(
            OperationDisposition::Cancelled,
            Some(OperationStopReason::UserCancellation)
        )
        .validate(),
        Ok(())
    );
    assert_eq!(
        metadata(
            OperationDisposition::Interrupted,
            Some(OperationStopReason::Deadline)
        )
        .validate(),
        Err(INCONSISTENT)
    );
    assert_eq!(
        metadata(OperationDisposition::Succeeded, None).validate(),
        Err(ValidationError(
            "successful operation must have completed effects"
        ))
    );
}
