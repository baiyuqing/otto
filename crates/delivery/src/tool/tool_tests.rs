//! The `start_delivery_task` contract the model sees: the tool definition,
//! the argument limits and their error text, the unapproved `execute` path
//! and the revalidation of an approval subject.

use super::*;
use crate::tests::{approval, raw};
use std::sync::Mutex;

const OBJECTIVE_ERROR: &str = "objective must be between 1 and 16384 bytes";
const SOURCE_REFS_ERROR: &str = "source_refs must contain at most 32 bounded references";

/// Records each admitted request and returns one fixed preview.
struct RecordingPreflight {
    requests: Mutex<Vec<Request>>,
}

#[async_trait]
impl Preflight for RecordingPreflight {
    async fn preview(
        &self,
        source_workspace: &str,
        request: &Request,
        _cancel: &CancellationToken,
    ) -> Result<Preview, String> {
        self.requests.lock().unwrap().push(request.clone());
        let root = PathBuf::from("/target");
        Ok(Preview {
            source_workspace: source_workspace.into(),
            plan: WorktreePlan {
                target: Target {
                    repository: root.clone(),
                    common_dir: root.join(".git"),
                },
                delivery_id: "d1".into(),
                branch: "agent/test".into(),
                path: root.join(".otto/delivery-worktrees/d1"),
            },
            base: "a".repeat(40),
            handoff: handoff("fixed objective", Vec::<(String, String)>::new())?,
        })
    }
}

struct RecordingService {
    prepares: Mutex<Vec<String>>,
}

#[async_trait]
impl Service for RecordingService {
    async fn prepare(&self, approval_id: &str, preview: &Preview) -> Result<Receipt, String> {
        self.prepares.lock().unwrap().push(approval_id.into());
        Ok(Receipt {
            id: approval_id.into(),
            preview: preview.clone(),
            base: preview.base.clone(),
        })
    }

    async fn start(
        &self,
        receipt: &Receipt,
        _cancel: &CancellationToken,
    ) -> Result<String, String> {
        Ok(receipt.id.clone())
    }
}

struct Fixture {
    tool: StartDeliveryTask,
    preflight: Arc<RecordingPreflight>,
    service: Arc<RecordingService>,
}

fn fixture() -> Fixture {
    let preflight = Arc::new(RecordingPreflight {
        requests: Mutex::new(Vec::new()),
    });
    let service = Arc::new(RecordingService {
        prepares: Mutex::new(Vec::new()),
    });
    Fixture {
        tool: StartDeliveryTask::new("/source".into(), service.clone(), preflight.clone()),
        preflight,
        service,
    }
}

impl Fixture {
    async fn spec(&self, arguments: &str) -> Result<ApprovalSpec, ToolResult> {
        self.tool
            .approval_spec_async(&raw(arguments), &CancellationToken::new())
            .await
            .map(|spec| spec.expect("a delivery always needs an approval"))
    }

    async fn refusal(&self, arguments: &str) -> ToolResult {
        self.spec(arguments)
            .await
            .err()
            .expect("the arguments are refused")
    }

    fn previewed(&self) -> Vec<Request> {
        self.preflight.requests.lock().unwrap().clone()
    }

    fn prepared(&self) -> Vec<String> {
        self.service.prepares.lock().unwrap().clone()
    }
}

fn arguments(objective: &str, source_refs: &[String]) -> String {
    json!({"target": "/target", "objective": objective, "source_refs": source_refs}).to_string()
}

fn refused(message: &str) -> ToolResult {
    error_result(message).not_started()
}

fn numbered_refs(count: usize) -> Vec<String> {
    (1..=count)
        .map(|index| format!("message:{index}"))
        .collect()
}

#[test]
fn definition_is_the_documented_model_contract() {
    let definition = fixture().tool.definition();
    assert_eq!(definition.name, "start_delivery_task");
    assert_eq!(
        definition.description,
        "Prepare a separately authorized delivery task in another admitted Git repository. \
         The source workspace stays read-only; a future target worktree becomes the task's only writable root. \
         This always requires user authorization and does not grant GitHub, network, or unsandboxed Bash access."
    );
    let schema: serde_json::Value =
        serde_json::from_str(definition.parameters.as_ref().unwrap().get()).unwrap();
    assert_eq!(
        schema,
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "target": {"type": "string", "description": "Absolute path to an admitted primary Git checkout."},
                "objective": {"type": "string", "description": "The delivery objective for the isolated target task."},
                "branch": {"type": "string", "description": "Optional new branch; defaults to agent/<objective slug>."},
                "source_refs": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Bounded references already selected from source context; not filesystem paths."
                }
            },
            "required": ["target", "objective"]
        })
    );
}

#[tokio::test]
async fn execute_without_an_approval_is_refused_before_any_effect() {
    let fixture = fixture();
    let result = fixture
        .tool
        .execute(
            &raw(r#"{"target":"/target","objective":"ship"}"#),
            &CancellationToken::new(),
        )
        .await;
    assert_eq!(
        result,
        refused("start_delivery_task requires the approval-enabled tool registry")
    );
    assert!(fixture.previewed().is_empty());
    assert!(fixture.prepared().is_empty());
}

#[tokio::test]
async fn objective_of_16384_bytes_is_accepted_and_a_longer_or_blank_one_refused() {
    let fixture = fixture();
    let at_limit = "o".repeat(16_384);
    fixture.spec(&arguments(&at_limit, &[])).await.unwrap();
    let previewed = fixture.previewed();
    assert_eq!(previewed.len(), 1);
    assert_eq!(previewed[0].objective, at_limit);

    for objective in ["o".repeat(16_385), " \n\t".to_string()] {
        assert_eq!(
            fixture.refusal(&arguments(&objective, &[])).await,
            refused(OBJECTIVE_ERROR),
            "{} bytes",
            objective.len()
        );
    }
    assert_eq!(fixture.previewed().len(), 1);
}

#[tokio::test]
async fn thirty_two_source_refs_and_a_4096_byte_ref_are_accepted() {
    let fixture = fixture();
    let thirty_two = numbered_refs(32);
    let long = vec!["r".repeat(4_096)];
    fixture.spec(&arguments("ship", &thirty_two)).await.unwrap();
    fixture.spec(&arguments("ship", &long)).await.unwrap();
    let source_refs: Vec<Vec<String>> = fixture
        .previewed()
        .into_iter()
        .map(|request| request.source_refs)
        .collect();
    assert_eq!(source_refs, vec![thirty_two, long]);
}

#[tokio::test]
async fn source_refs_over_a_limit_or_with_an_empty_or_nul_item_are_refused() {
    let fixture = fixture();
    let cases = [
        ("33 references", numbered_refs(33)),
        ("4097-byte reference", vec!["r".repeat(4_097)]),
        ("empty reference", vec![String::new()]),
        ("reference with NUL", vec!["message:\u{0}1".to_string()]),
    ];
    for (name, source_refs) in cases {
        assert_eq!(
            fixture.refusal(&arguments("ship", &source_refs)).await,
            refused(SOURCE_REFS_ERROR),
            "{name}"
        );
    }
    assert!(fixture.previewed().is_empty());
}

#[tokio::test]
async fn approval_whose_version_or_details_alone_differ_is_refused() {
    let fixture = fixture();
    let arguments = r#"{"target":"/target","objective":"ship"}"#;
    let spec = fixture.spec(arguments).await.unwrap();

    let mut stale_version = approval("a1", &spec);
    stale_version.subject.version = "0".repeat(64);
    assert_ne!(stale_version.subject.version, spec.version);
    let mut stale_details = approval("a2", &spec);
    stale_details.subject.details = spec.details.replace("agent/test", "agent/other");
    assert_ne!(stale_details.subject.details, spec.details);

    for request in [stale_version, stale_details] {
        let error = fixture
            .tool
            .apply_approval(&raw(arguments), &CancellationToken::new(), &request)
            .await
            .unwrap_err();
        assert_eq!(
            error, "delivery target changed after approval",
            "{}",
            request.id
        );
    }
    assert!(fixture.prepared().is_empty());

    fixture
        .tool
        .apply_approval(
            &raw(arguments),
            &CancellationToken::new(),
            &approval("a3", &spec),
        )
        .await
        .unwrap();
    assert_eq!(fixture.prepared(), ["a3"]);
}
