//! Tests of the memory tools against a fake `MemoryService` that records every
//! request it receives: tool registration, argument decoding, scope selection,
//! the requests sent for `memory_search`, `remember` and `forget`, and the
//! error and outcome mapping of the results.
use super::*;
use otto_core::model::{EffectCertainty, OperationDisposition, OperationOutcome, RetrySafety};
use otto_core::operation::OperationControl;
use std::sync::Mutex;

const SERVICE: &str = "fake-memory";

fn user() -> Scope {
    Scope {
        namespace: "user".into(),
        id: "user-id".into(),
    }
}

fn workspace() -> Scope {
    Scope {
        namespace: "workspace".into(),
        id: "workspace-id".into(),
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Call {
    Recall(RecallRequest),
    Inspect(InspectRequest),
    Remember(RememberRequest),
    Forget(ForgetRequest),
}

/// What the fake returns for an inspect of one scope namespace. A namespace
/// without an entry returns no items.
#[derive(Clone, Copy)]
enum Inspect {
    Found,
    Fail(ErrorKind),
}

struct Fake {
    description: ServiceDescription,
    inspect: BTreeMap<&'static str, Inspect>,
    recall_error: Option<ErrorKind>,
    write_error: Option<ErrorKind>,
    admission: Admission,
    completion: Completion,
    calls: Mutex<Vec<Call>>,
}

impl Fake {
    fn new(capabilities: Vec<Capability>) -> Self {
        let mut description = ServiceDescription::new(SERVICE.into());
        description.capabilities = vec![
            Capability::new(Operation::Recall),
            Capability::new(Operation::Inspect),
        ];
        description.capabilities.extend(capabilities);
        Self {
            description,
            inspect: BTreeMap::new(),
            recall_error: None,
            write_error: None,
            admission: Admission::Acknowledged,
            completion: Completion::Complete,
            calls: Mutex::new(Vec::new()),
        }
    }
    fn writable() -> Self {
        Self::new(vec![
            capability(Operation::Remember, true, &[], &[]),
            capability(
                Operation::Forget,
                true,
                &[ForgetTargetKind::Item],
                &[ForgetLevel::Suppress],
            ),
        ])
    }
    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }
    fn record(&self, call: Call) {
        self.calls.lock().unwrap().push(call);
    }
    fn receipt(&self, request_id: &str, forget: bool) -> Receipt {
        Receipt {
            request_id: request_id.into(),
            admission: self.admission,
            completion: self.completion,
            visibility: Visibility::Unknown,
            items: Vec::new(),
            forget_coverage: forget.then(|| ForgetCoverage {
                achieved: vec![ForgetLevel::Suppress],
                remaining: Vec::new(),
            }),
        }
    }
}

#[async_trait::async_trait]
impl MemoryService for Fake {
    fn describe(&self) -> ServiceDescription {
        self.description.clone()
    }
    async fn recall(
        &self,
        request: &RecallRequest,
        _: &dyn OperationControl,
    ) -> Result<RecallResult> {
        self.record(Call::Recall(request.clone()));
        if let Some(kind) = self.recall_error {
            return Err(Error::new(kind));
        }
        Ok(RecallResult {
            items: Vec::new(),
            used_tokens: Some(0),
            coverage: Coverage::Complete,
        })
    }
    async fn inspect(
        &self,
        request: &InspectRequest,
        _: &dyn OperationControl,
    ) -> Result<InspectResult> {
        self.record(Call::Inspect(request.clone()));
        let InspectQuery::Get(reference) = &request.query else {
            return Err(Error::new(ErrorKind::Unsupported));
        };
        let items = match self.inspect.get(reference.scope.namespace.as_str()) {
            Some(Inspect::Fail(kind)) => return Err(Error::new(*kind)),
            Some(Inspect::Found) => vec![item(reference.clone())],
            None => Vec::new(),
        };
        Ok(InspectResult {
            items,
            next_cursor: String::new(),
            state: String::new(),
        })
    }
    async fn remember(
        &self,
        request: &RememberRequest,
        _: &dyn OperationControl,
    ) -> Result<Receipt> {
        self.record(Call::Remember(request.clone()));
        if let Some(kind) = self.write_error {
            return Err(Error::new(kind));
        }
        Ok(self.receipt(&request.request_id, false))
    }
    async fn forget(&self, request: &ForgetRequest, _: &dyn OperationControl) -> Result<Receipt> {
        self.record(Call::Forget(request.clone()));
        if let Some(kind) = self.write_error {
            return Err(Error::new(kind));
        }
        Ok(self.receipt(&request.request_id, true))
    }
}

fn capability(
    operation: Operation,
    delegated: bool,
    targets: &[ForgetTargetKind],
    levels: &[ForgetLevel],
) -> Capability {
    let mut capability = Capability::new(operation);
    capability.supports_delegated_learning = delegated;
    capability.forget_targets = targets.to_vec();
    capability.forget_levels = levels.to_vec();
    capability
}

/// The item the fake returns for an inspect of `reference`.
fn item(reference: MemoryRef) -> RecallItem {
    RecallItem {
        content: Content::Text(format!("note in {}", reference.scope.namespace)),
        reference: Some(reference),
        sources: Vec::new(),
        effective_at: None,
        metadata: BTreeMap::new(),
    }
}

fn reference(scope: Scope, id: &str, revision: Option<&str>) -> MemoryRef {
    MemoryRef {
        service: SERVICE.into(),
        scope,
        id: id.into(),
        revision: revision.map(str::to_owned),
    }
}

/// The host context: both scopes are readable, the workspace is the write
/// scope. The tools replace the origin with `Model`.
fn context() -> MemoryContext {
    MemoryContext {
        principal: "host-user".into(),
        scopes: vec![user(), workspace()],
        write_scope: Some(workspace()),
        workspace_id: None,
        session_id: None,
        task_id: None,
        origin: Origin::Human,
    }
}

/// The context a write to `scope` carries: only that scope, as write scope.
fn write_context(scope: Scope) -> MemoryContext {
    MemoryContext {
        scopes: vec![scope.clone()],
        write_scope: Some(scope),
        origin: Origin::Model,
        ..context()
    }
}

fn client(fake: &Arc<Fake>) -> Arc<Client> {
    let service: Arc<dyn MemoryService> = fake.clone();
    Arc::new(
        Client::new(
            service,
            LearningGrant {
                scopes: vec![user(), workspace()],
                input_classes: vec!["explicit_memory".into()],
                background: false,
            },
        )
        .unwrap(),
    )
}

fn service_tool(fake: &Arc<Fake>, operation: Operation) -> ServiceTool {
    ServiceTool {
        client: client(fake),
        context: context(),
        operation,
        max_output: 4096,
    }
}

async fn run(fake: &Arc<Fake>, operation: Operation, arguments: &str) -> ToolResult {
    let arguments = RawValue::from_string(arguments.into()).unwrap();
    service_tool(fake, operation)
        .execute(&arguments, &CancellationToken::new())
        .await
}

fn names(fake: Fake) -> Vec<String> {
    tools(client(&Arc::new(fake)), context(), 4096)
        .iter()
        .map(|tool| tool.definition().name)
        .collect()
}

fn unknown_effect() -> Option<OperationOutcome> {
    Some(OperationOutcome {
        disposition: OperationDisposition::Error,
        effect_certainty: EffectCertainty::Unknown,
        stop_reason: None,
    })
}

#[test]
fn tools_registers_remember_and_forget_only_for_declared_delegated_learning() {
    assert_eq!(names(Fake::new(Vec::new())), ["memory_search"]);
    assert_eq!(
        names(Fake::writable()),
        ["memory_search", "remember", "forget"]
    );
    let item_suppress = |delegated| {
        capability(
            Operation::Forget,
            delegated,
            &[ForgetTargetKind::Item],
            &[ForgetLevel::Suppress],
        )
    };
    assert_eq!(
        names(Fake::new(vec![
            capability(Operation::Remember, false, &[], &[]),
            item_suppress(false),
        ])),
        ["memory_search"]
    );
    assert_eq!(
        names(Fake::new(vec![item_suppress(true)])),
        ["memory_search", "forget"]
    );
}

#[test]
fn tools_registers_forget_only_with_item_targets_and_suppression() {
    let remember = || capability(Operation::Remember, true, &[], &[]);
    for (targets, levels) in [
        (
            &[ForgetTargetKind::Scope, ForgetTargetKind::Source][..],
            &[ForgetLevel::Suppress][..],
        ),
        (
            &[ForgetTargetKind::Item, ForgetTargetKind::Scope][..],
            &[ForgetLevel::Invalidate, ForgetLevel::DeleteActive][..],
        ),
    ] {
        let fake = Fake::new(vec![
            remember(),
            capability(Operation::Forget, true, targets, levels),
        ]);
        assert_eq!(
            names(fake),
            ["memory_search", "remember"],
            "{targets:?} {levels:?}"
        );
    }
}

#[test]
fn service_definition_names_each_operation_and_its_required_arguments() {
    for (operation, name, required) in [
        (Operation::Recall, "memory_search", serde_json::Value::Null),
        (Operation::Remember, "remember", json!(["text"])),
        (Operation::Forget, "forget", json!(["id"])),
    ] {
        let definition = service_definition(operation);
        assert_eq!(definition.name, name);
        let schema: serde_json::Value =
            serde_json::from_str(definition.parameters.unwrap().get()).unwrap();
        assert_eq!(schema["required"], required, "{name}");
    }
}

#[test]
fn retry_safety_is_read_only_for_search_and_non_idempotent_for_writes() {
    let fake = Arc::new(Fake::writable());
    for (operation, constant, safety) in [
        (
            Operation::Recall,
            MEMORY_SEARCH_RETRY,
            RetrySafety::ReadOnly,
        ),
        (
            Operation::Remember,
            REMEMBER_RETRY,
            RetrySafety::NonIdempotent,
        ),
        (Operation::Forget, FORGET_RETRY, RetrySafety::NonIdempotent),
    ] {
        let tool = service_tool(&fake, operation);
        assert_eq!(tool.retry_safety(), safety);
        assert_eq!(constant, (tool.definition().name.as_str(), safety));
    }
}

/// The inspect request `memory_search` sends for `id` in `scope`.
fn inspect_call(scope: Scope, id: &str, revision: Option<&str>) -> Call {
    Call::Inspect(InspectRequest {
        context: MemoryContext {
            origin: Origin::Model,
            ..context()
        },
        query: InspectQuery::Get(reference(scope, id, revision)),
    })
}

/// The search result for the items the fake returned for `found`.
fn found(found: &[MemoryRef]) -> (String, String) {
    let items: Vec<_> = found.iter().cloned().map(item).collect();
    (
        serde_json::to_string(&items).unwrap(),
        serde_json::to_string(&found).unwrap(),
    )
}

fn assert_search(result: &ToolResult, expected: &[MemoryRef]) {
    let (content, persisted) = found(expected);
    assert!(!result.is_error, "{}", result.content);
    assert_eq!(result.content, content);
    assert_eq!(result.persisted, Some(PersistedOverride::turn(persisted)));
    assert_eq!(result.outcome_override, None);
}

#[tokio::test]
async fn search_by_id_inspects_scopes_in_order_until_one_returns_the_item() {
    let mut fake = Fake::writable();
    fake.inspect.insert("workspace", Inspect::Found);
    let fake = Arc::new(fake);
    let result = run(&fake, Operation::Recall, r#"{"id":"item-1"}"#).await;
    assert_search(&result, &[reference(workspace(), "item-1", None)]);
    assert_eq!(
        fake.calls(),
        [
            inspect_call(user(), "item-1", None),
            inspect_call(workspace(), "item-1", None)
        ]
    );

    let mut fake = Fake::writable();
    fake.inspect.insert("user", Inspect::Found);
    fake.inspect.insert("workspace", Inspect::Found);
    let fake = Arc::new(fake);
    let result = run(&fake, Operation::Recall, r#"{"id":"item-1"}"#).await;
    assert_search(&result, &[reference(user(), "item-1", None)]);
    assert_eq!(fake.calls(), [inspect_call(user(), "item-1", None)]);
}

#[tokio::test]
async fn search_by_id_inspects_only_the_named_scope_and_passes_the_opaque_revision() {
    let both = || {
        let mut fake = Fake::writable();
        fake.inspect.insert("user", Inspect::Found);
        fake.inspect.insert("workspace", Inspect::Found);
        Arc::new(fake)
    };
    let fake = both();
    let arguments = r#"{"id":"item-1","scope_namespace":"workspace","opaque_revision":"rev-9"}"#;
    let result = run(&fake, Operation::Recall, arguments).await;
    assert_search(&result, &[reference(workspace(), "item-1", Some("rev-9"))]);
    assert_eq!(
        fake.calls(),
        [inspect_call(workspace(), "item-1", Some("rev-9"))]
    );

    let fake = both();
    let arguments = r#"{"id":"item-1","scope_namespace":"workspace","scope_id":"workspace-id"}"#;
    let result = run(&fake, Operation::Recall, arguments).await;
    assert_search(&result, &[reference(workspace(), "item-1", None)]);
    assert_eq!(fake.calls(), [inspect_call(workspace(), "item-1", None)]);
}

#[tokio::test]
async fn search_by_id_treats_an_empty_opaque_revision_as_omitted() {
    let mut fake = Fake::writable();
    fake.inspect.insert("user", Inspect::Found);
    let fake = Arc::new(fake);
    let arguments = r#"{"id":"item-1","scope_namespace":"user","opaque_revision":""}"#;
    let result = run(&fake, Operation::Recall, arguments).await;
    assert_search(&result, &[reference(user(), "item-1", None)]);
    assert_eq!(fake.calls(), [inspect_call(user(), "item-1", None)]);
}

#[tokio::test]
async fn search_by_id_with_another_scope_id_inspects_nothing() {
    let mut fake = Fake::writable();
    fake.inspect.insert("workspace", Inspect::Found);
    let fake = Arc::new(fake);
    let arguments = r#"{"id":"item-1","scope_namespace":"workspace","scope_id":"other-id"}"#;
    let result = run(&fake, Operation::Recall, arguments).await;
    assert_search(&result, &[]);
    assert_eq!(fake.calls(), []);
}

#[tokio::test]
async fn search_by_id_skips_a_conflict_and_stops_at_any_other_error() {
    let mut fake = Fake::writable();
    fake.inspect
        .insert("user", Inspect::Fail(ErrorKind::Conflict));
    fake.inspect.insert("workspace", Inspect::Found);
    let fake = Arc::new(fake);
    let result = run(&fake, Operation::Recall, r#"{"id":"item-1"}"#).await;
    assert_search(&result, &[reference(workspace(), "item-1", None)]);
    assert_eq!(fake.calls().len(), 2);

    let mut fake = Fake::writable();
    fake.inspect
        .insert("user", Inspect::Fail(ErrorKind::Unavailable));
    fake.inspect.insert("workspace", Inspect::Found);
    let fake = Arc::new(fake);
    let result = run(&fake, Operation::Recall, r#"{"id":"item-1"}"#).await;
    assert!(result.is_error);
    assert_eq!(result.content, "memory service unavailable");
    assert_eq!(result.outcome_override, None);
    assert_eq!(fake.calls(), [inspect_call(user(), "item-1", None)]);
}

#[tokio::test]
async fn search_error_from_recall_has_no_outcome_override() {
    let mut fake = Fake::writable();
    fake.recall_error = Some(ErrorKind::Unavailable);
    let fake = Arc::new(fake);
    let result = run(&fake, Operation::Recall, r#"{"query":"tabs"}"#).await;
    assert!(result.is_error);
    assert_eq!(result.content, "memory service unavailable");
    assert_eq!(result.outcome_override, None);
    assert_eq!(fake.calls().len(), 1);
}

fn remembered(fake: &Fake) -> RememberRequest {
    match fake.calls().as_slice() {
        [Call::Remember(request)] => request.clone(),
        calls => panic!("expected one remember request, got {calls:?}"),
    }
}

fn forgotten(fake: &Fake) -> ForgetRequest {
    match fake.calls().as_slice() {
        [Call::Forget(request)] => request.clone(),
        calls => panic!("expected one forget request, got {calls:?}"),
    }
}

/// The success result of a write whose receipt `fake` built for `request_id`.
fn assert_receipt(result: &ToolResult, fake: &Fake, request_id: &str, forget: bool) {
    assert!(!result.is_error, "{}", result.content);
    assert_eq!(
        result.content,
        serde_json::to_string(&fake.receipt(request_id, forget)).unwrap()
    );
    assert_eq!(result.outcome_override, None);
}

#[tokio::test]
async fn remember_sends_text_metadata_and_the_default_workspace_scope() {
    let fake = Arc::new(Fake::writable());
    let arguments = r#"{"text":"use tabs","kind":"preference","reason":"","labels":["style","tabs"],"confidence":0.75,"key":"editor.indent"}"#;
    let result = run(&fake, Operation::Remember, arguments).await;
    let request = remembered(&fake);
    assert_receipt(&result, &fake, &request.request_id, false);
    assert_eq!(request.key.as_deref(), Some("editor.indent"));
    assert_eq!(request.context, write_context(workspace()));
    assert_eq!(request.content, Content::Text("use tabs".into()));
    assert_eq!(request.target, None);
    assert_eq!(
        request.metadata,
        BTreeMap::from([
            ("confidence".to_owned(), "0.75".to_owned()),
            ("kind".to_owned(), "preference".to_owned()),
            ("labels".to_owned(), "style,tabs".to_owned()),
        ])
    );
}

#[tokio::test]
async fn remember_selects_the_named_destination_scope() {
    for (arguments, scope) in [
        (r#"{"text":"t","confidence":1}"#, workspace()),
        (r#"{"text":"t","confidence":1,"scope":""}"#, workspace()),
        (
            r#"{"text":"t","confidence":1,"scope":"workspace"}"#,
            workspace(),
        ),
        (r#"{"text":"t","confidence":1,"scope":"user"}"#, user()),
        (
            r#"{"text":"t","confidence":1,"scope":"workspace","scope_id":"workspace-id"}"#,
            workspace(),
        ),
        // Without target_id, scope_namespace names no reference and is not
        // the destination.
        (
            r#"{"text":"t","confidence":1,"scope_namespace":"user"}"#,
            workspace(),
        ),
    ] {
        let fake = Arc::new(Fake::writable());
        let result = run(&fake, Operation::Remember, arguments).await;
        let request = remembered(&fake);
        assert_receipt(&result, &fake, &request.request_id, false);
        assert_eq!(request.context, write_context(scope), "{arguments}");
        assert_eq!(request.target, None, "{arguments}");
    }
}

#[tokio::test]
async fn remember_update_targets_the_item_in_the_reference_scope() {
    let fake = Arc::new(Fake::writable());
    let arguments = r#"{"text":"t","confidence":1,"target_id":"item-7","scope_namespace":"user","base_revision":3,"opaque_revision":"rev-3"}"#;
    let result = run(&fake, Operation::Remember, arguments).await;
    let request = remembered(&fake);
    assert_receipt(&result, &fake, &request.request_id, false);
    assert_eq!(request.context, write_context(user()));
    assert_eq!(
        request.target,
        Some(reference(user(), "item-7", Some("rev-3")))
    );
}

#[tokio::test]
async fn remember_accepts_base_revision_zero_or_with_an_opaque_revision() {
    for arguments in [
        r#"{"text":"t","confidence":1,"base_revision":0}"#,
        r#"{"text":"t","confidence":1,"base_revision":4,"opaque_revision":"rev-4"}"#,
    ] {
        let fake = Arc::new(Fake::writable());
        let result = run(&fake, Operation::Remember, arguments).await;
        let request = remembered(&fake);
        assert_receipt(&result, &fake, &request.request_id, false);
    }
}

async fn assert_refused(operation: Operation, arguments: &str, kind: ErrorKind) {
    let fake = Arc::new(Fake::writable());
    let result = run(&fake, operation, arguments).await;
    assert!(result.is_error, "{arguments}");
    assert_eq!(result.content, Error::new(kind).detail, "{arguments}");
    assert_eq!(result.outcome_override, None, "{arguments}");
    assert_eq!(fake.calls(), [], "{arguments}");
}

#[tokio::test]
async fn remember_refuses_bad_revisions_and_unauthorized_scopes_before_the_service() {
    for (arguments, kind) in [
        (r#"{"text":"t","base_revision":4}"#, ErrorKind::InvalidInput),
        (
            r#"{"text":"t","base_revision":4,"opaque_revision":""}"#,
            ErrorKind::InvalidInput,
        ),
        (
            r#"{"text":"t","scope":"elsewhere"}"#,
            ErrorKind::Unauthorized,
        ),
        (
            r#"{"text":"t","scope_id":"other-id"}"#,
            ErrorKind::Unauthorized,
        ),
    ] {
        assert_refused(Operation::Remember, arguments, kind).await;
    }
}

#[tokio::test]
async fn forget_suppresses_the_item_in_the_selected_scope() {
    for (arguments, scope, revision) in [
        (r#"{"id":"item-3"}"#, workspace(), None),
        (
            r#"{"id":"item-3","scope_id":"workspace-id"}"#,
            workspace(),
            None,
        ),
        (r#"{"id":"item-3","scope":"user"}"#, user(), None),
        (
            r#"{"id":"item-3","scope":"workspace","scope_namespace":"user"}"#,
            user(),
            None,
        ),
        (
            r#"{"id":"item-3","revision":2,"opaque_revision":"rev-2"}"#,
            workspace(),
            Some("rev-2"),
        ),
    ] {
        let fake = Arc::new(Fake::writable());
        let result = run(&fake, Operation::Forget, arguments).await;
        let request = forgotten(&fake);
        assert_receipt(&result, &fake, &request.request_id, true);
        assert_eq!(request.context, write_context(scope.clone()), "{arguments}");
        assert_eq!(
            request.target,
            ForgetTarget::Item(reference(scope, "item-3", revision)),
            "{arguments}"
        );
        assert_eq!(request.coverage, ForgetLevel::Suppress);
    }
}

#[tokio::test]
async fn forget_refuses_bad_revisions_and_unauthorized_scopes_before_the_service() {
    for (arguments, kind) in [
        (r#"{"id":"item-3","revision":2}"#, ErrorKind::InvalidInput),
        (
            r#"{"id":"item-3","scope_id":"other-id"}"#,
            ErrorKind::Unauthorized,
        ),
        (
            r#"{"id":"item-3","scope":"elsewhere"}"#,
            ErrorKind::Unauthorized,
        ),
    ] {
        assert_refused(Operation::Forget, arguments, kind).await;
    }
}

#[tokio::test]
async fn write_errors_after_admission_report_an_unknown_effect() {
    for (operation, arguments) in [
        (Operation::Remember, r#"{"text":"t"}"#),
        (Operation::Forget, r#"{"id":"item-3"}"#),
    ] {
        let mut fake = Fake::writable();
        fake.write_error = Some(ErrorKind::Unavailable);
        let fake = Arc::new(fake);
        let result = run(&fake, operation, arguments).await;
        assert!(result.is_error);
        assert_eq!(result.content, "memory service unavailable");
        assert_eq!(result.outcome_override, unknown_effect(), "{arguments}");
        assert_eq!(fake.calls().len(), 1);
    }
}

fn receipt(admission: Admission, completion: Completion) -> Receipt {
    Receipt {
        request_id: "request-1".into(),
        admission,
        completion,
        visibility: Visibility::Pending,
        items: Vec::new(),
        forget_coverage: None,
    }
}

#[test]
fn receipt_result_reports_incomplete_and_unknown_receipts() {
    for (admission, completion, is_error, outcome) in [
        (Admission::Acknowledged, Completion::Complete, false, None),
        (Admission::Acknowledged, Completion::Partial, true, None),
        (Admission::Acknowledged, Completion::Failed, true, None),
        (Admission::Rejected, Completion::Failed, true, None),
        (
            Admission::Acknowledged,
            Completion::Pending,
            true,
            unknown_effect(),
        ),
        (
            Admission::Acknowledged,
            Completion::Unknown,
            true,
            unknown_effect(),
        ),
        (
            Admission::Unknown,
            Completion::Complete,
            true,
            unknown_effect(),
        ),
    ] {
        let value = receipt(admission, completion);
        let result = receipt_result(value.clone());
        assert_eq!(
            result,
            ToolResult {
                content: serde_json::to_string(&value).unwrap(),
                persisted: None,
                is_error,
                outcome_override: outcome,
            },
            "{admission:?} {completion:?}"
        );
    }
}

#[tokio::test]
async fn remember_result_carries_the_receipt_state() {
    let mut fake = Fake::writable();
    fake.completion = Completion::Pending;
    let fake = Arc::new(fake);
    let result = run(&fake, Operation::Remember, r#"{"text":"t"}"#).await;
    let request = remembered(&fake);
    assert!(result.is_error);
    assert_eq!(
        result.content,
        serde_json::to_string(&fake.receipt(&request.request_id, false)).unwrap()
    );
    assert_eq!(result.outcome_override, unknown_effect());
}
