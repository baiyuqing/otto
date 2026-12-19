//! Bounds and relations checked by the memory `validate` methods. Each test
//! checks the value at a documented limit and the first value past it.

use super::*;

fn invalid() -> Error {
    Error::new(ErrorKind::InvalidInput)
}

fn unauthorized() -> Error {
    Error::new(ErrorKind::Unauthorized)
}

fn scope(namespace: &str, id: &str) -> Scope {
    Scope {
        namespace: namespace.into(),
        id: id.into(),
    }
}

fn source(id: &str, role: &str) -> SourceRef {
    SourceRef {
        id: id.into(),
        role: role.into(),
        occurred_at: None,
        trust: Trust::Local,
    }
}

fn text_of(bytes: usize) -> Content {
    Content::Text("x".repeat(bytes))
}

/// `count` entries named `k00`, `k01`, ... with values of `value_bytes` bytes.
fn entries(count: usize, value_bytes: usize) -> std::collections::BTreeMap<String, String> {
    (0..count)
        .map(|i| (format!("k{i:02}"), "v".repeat(value_bytes)))
        .collect()
}

#[test]
fn scope_namespace_priority_follows_decreasing_conflict_authority() {
    assert!(ScopeNamespace::Workspace.priority() > ScopeNamespace::User.priority());
}

#[test]
fn content_byte_len_counts_text_and_both_resource_fields() {
    assert_eq!(Content::Text("abc".into()).byte_len(), 3);
    let resource = Content::Resource {
        uri: "https://example.test/a".into(),
        media_type: "text/plain".into(),
    };
    assert_eq!(resource.byte_len(), 32);
}

#[test]
fn content_is_at_most_8_kib() {
    assert_eq!(MAX_CONTENT_BYTES, 8192);
    text_of(8192).validate().unwrap();
    assert_eq!(text_of(8193).validate(), Err(invalid()));
}

#[test]
fn recall_query_is_at_most_8_kib() {
    let mut request = request();
    request.query = "x".repeat(8192);
    request.validate().unwrap();
    request.query.push('x');
    assert_eq!(request.validate(), Err(invalid()));
}

#[test]
fn recall_limit_and_token_budget_have_inclusive_bounds() {
    for limit in [1, MAX_ITEMS] {
        let mut request = request();
        request.limit = limit;
        request.validate().unwrap();
    }
    for limit in [0, MAX_ITEMS + 1] {
        let mut request = request();
        request.limit = limit;
        assert_eq!(request.validate(), Err(invalid()), "limit {limit}");
    }
    for budget in [1, MAX_TOKEN_BUDGET] {
        let mut request = request();
        request.token_budget = budget;
        request.validate().unwrap();
    }
    for budget in [0, MAX_TOKEN_BUDGET + 1] {
        let mut request = request();
        request.token_budget = budget;
        assert_eq!(request.validate(), Err(invalid()), "budget {budget}");
    }
}

#[test]
fn context_requires_1_to_16_valid_scopes_and_valid_optional_ids() {
    let mut context = context();
    context.scopes = (0..16).map(|i| scope("user", &format!("u{i}"))).collect();
    context.validate().unwrap();
    context.scopes.push(scope("user", "u16"));
    assert_eq!(context.validate(), Err(invalid()));
    context.scopes.clear();
    assert_eq!(context.validate(), Err(invalid()));

    for bad in [scope("has space", "u1"), scope(&"n".repeat(33), "u1")] {
        let mut context = super::context();
        context.scopes = vec![bad];
        assert_eq!(context.validate(), Err(invalid()));
    }

    let mut context = super::context();
    context.workspace_id = Some("ws-1".into());
    context.session_id = Some("session-1".into());
    context.task_id = Some("task-1".into());
    context.validate().unwrap();
    context.workspace_id = Some("bad id".into());
    assert_eq!(context.validate(), Err(invalid()));
}

#[test]
fn reference_revision_must_be_an_opaque_id() {
    let mut reference = reference();
    reference.revision = Some("rev-1".into());
    reference.validate(&context(), "test-service").unwrap();
    reference.revision = Some("bad rev".into());
    assert_eq!(
        reference.validate(&context(), "test-service"),
        Err(invalid())
    );
}

#[test]
fn recall_item_sources_are_bounded_and_each_validated() {
    let mut item = item();
    item.sources = (0..MAX_ITEMS)
        .map(|i| source(&format!("s{i}"), "user"))
        .collect();
    item.validate(&context(), "test-service").unwrap();
    item.sources.push(source("s64", "user"));
    assert_eq!(item.validate(&context(), "test-service"), Err(invalid()));
    for bad in [source("", "user"), source("s1", "bad role")] {
        item.sources = vec![bad];
        assert_eq!(item.validate(&context(), "test-service"), Err(invalid()));
    }
}

#[test]
fn request_metadata_is_at_most_4_kib_of_json() {
    let mut request = RememberRequest {
        key: None,
        context: context(),
        request_id: "req-1".into(),
        content: Content::Text("hello".into()),
        target: Some(reference()),
        metadata: entries(8, 400),
    };
    // 8 entries of `"kNN":"<400 bytes>"` (408 bytes) serialize to 3273 bytes.
    request.validate("test-service").unwrap();
    // 10 entries of 500-byte values serialize to 5091 bytes.
    request.metadata = entries(10, 500);
    assert_eq!(request.validate("test-service"), Err(invalid()));
}

#[test]
fn projection_metadata_is_at_most_8_kib_of_json() {
    let mut item = item();
    // 16 entries of `"kNN":"<500 bytes>"` (508 bytes) and separators: 8145 bytes.
    item.metadata = entries(16, 500);
    item.validate(&context(), "test-service").unwrap();
    // 17 such entries: 8654 bytes.
    item.metadata = entries(17, 500);
    assert_eq!(item.validate(&context(), "test-service"), Err(invalid()));
}

#[test]
fn recall_result_content_is_at_most_256_kib() {
    let mut request = request();
    request.limit = MAX_ITEMS;
    let full = |count: usize| RecallResult {
        items: (0..count)
            .map(|_| RecallItem {
                content: text_of(MAX_CONTENT_BYTES),
                ..item()
            })
            .collect(),
        used_tokens: None,
        coverage: Coverage::Partial,
    };
    // 32 items of 8 KiB are exactly 256 KiB.
    full(32).validate(&request, "test-service").unwrap();
    assert_eq!(full(33).validate(&request, "test-service"), Err(invalid()));
}

fn observation(event_id: &str, content: Content) -> Observation {
    Observation {
        event_id: event_id.into(),
        content,
        source: source("turn-1:0:0:0", "user"),
    }
}

fn observe(observations: Vec<Observation>) -> ObserveRequest {
    let mut context = context();
    context.write_scope = Some(context.scopes[0].clone());
    ObserveRequest {
        context,
        request_id: "req-1".into(),
        observations,
    }
}

#[test]
fn observe_requests_hold_1_to_64_observations_and_256_kib() {
    let large = |count: usize| {
        (0..count)
            .map(|i| observation(&format!("e{i}"), text_of(MAX_CONTENT_BYTES)))
            .collect::<Vec<_>>()
    };
    observe(vec![observation("e1", Content::Text("hello".into()))])
        .validate()
        .unwrap();
    // 32 observations of 8 KiB are exactly 256 KiB.
    observe(large(32)).validate().unwrap();
    assert_eq!(observe(large(33)).validate(), Err(invalid()));
    assert_eq!(observe(vec![]).validate(), Err(invalid()));
    let small = |count: usize| {
        (0..count)
            .map(|i| observation(&format!("e{i}"), Content::Text("hi".into())))
            .collect::<Vec<_>>()
    };
    observe(small(MAX_ITEMS)).validate().unwrap();
    assert_eq!(observe(small(MAX_ITEMS + 1)).validate(), Err(invalid()));
}

#[test]
fn observations_have_distinct_valid_event_ids_and_valid_fields() {
    let hello = || Content::Text("hello".into());
    assert_eq!(
        observe(vec![observation("e1", hello()), observation("e1", hello())]).validate(),
        Err(invalid())
    );
    assert_eq!(
        observe(vec![observation("bad id", hello())]).validate(),
        Err(invalid())
    );
    let mut bad_source = observation("e1", hello());
    bad_source.source.role = "bad role".into();
    assert_eq!(observe(vec![bad_source]).validate(), Err(invalid()));
}

#[test]
fn service_description_requires_version_1_and_forget_declarations() {
    let mut description = ServiceDescription::new("test-service".into());
    description
        .capabilities
        .push(Capability::new(Operation::Recall));
    description.validate().unwrap();
    description.version = 2;
    assert_eq!(description.validate(), Err(invalid()));
    description.version = 1;
    let mut forget = Capability::new(Operation::Forget);
    forget.forget_targets = vec![ForgetTargetKind::Item];
    description.capabilities.push(forget.clone());
    assert_eq!(description.validate(), Err(invalid()));
    forget.forget_targets.clear();
    forget.forget_levels = vec![ForgetLevel::Suppress];
    description.capabilities[1] = forget;
    assert_eq!(description.validate(), Err(invalid()));
}

#[test]
fn learning_grant_needs_admitted_scopes_and_bounded_input_classes() {
    let grant = || LearningGrant {
        scopes: vec![scope("user", "user-1")],
        input_classes: vec!["conversation".into()],
        background: false,
    };
    grant().validate(&context()).unwrap();

    let mut empty_scopes = grant();
    empty_scopes.scopes.clear();
    assert_eq!(empty_scopes.validate(&context()), Err(invalid()));

    // Over 16 scopes is invalid input before any scope is compared with the
    // context.
    let mut wide = grant();
    wide.scopes = (0..17).map(|i| scope("user", &format!("u{i}"))).collect();
    assert_eq!(wide.validate(&context()), Err(invalid()));

    let mut foreign = grant();
    foreign.scopes = vec![scope("user", "other-user")];
    assert_eq!(foreign.validate(&context()), Err(unauthorized()));

    let mut no_classes = grant();
    no_classes.input_classes.clear();
    assert_eq!(no_classes.validate(&context()), Err(invalid()));

    let mut many_classes = grant();
    many_classes.input_classes = (0..MAX_ITEMS).map(|i| format!("class-{i}")).collect();
    many_classes.validate(&context()).unwrap();
    many_classes.input_classes.push("class-64".into());
    assert_eq!(many_classes.validate(&context()), Err(invalid()));
}

#[test]
fn forget_requests_check_request_id_and_target() {
    let forget = |request_id: &str, target| ForgetRequest {
        context: context(),
        request_id: request_id.into(),
        target,
        coverage: ForgetLevel::Suppress,
    };
    forget("forget-1", ForgetTarget::Source(source("s1", "user")))
        .validate("test-service")
        .unwrap();
    assert_eq!(
        forget("", ForgetTarget::Source(source("s1", "user"))).validate("test-service"),
        Err(invalid())
    );
    assert_eq!(
        forget("forget-1", ForgetTarget::Source(source("s1", "bad role"))).validate("test-service"),
        Err(invalid())
    );
    assert_eq!(
        forget("forget-1", ForgetTarget::Scope(scope("user", "other-user")))
            .validate("test-service"),
        Err(unauthorized())
    );
}

fn list(limit: usize, cursor: &str) -> InspectRequest {
    InspectRequest {
        context: context(),
        query: InspectQuery::List {
            scope: context().scopes[0].clone(),
            limit,
            cursor: cursor.into(),
        },
    }
}

#[test]
fn inspect_list_bounds_limit_and_cursor() {
    for limit in [1, MAX_ITEMS] {
        list(limit, "").validate("test-service").unwrap();
    }
    for limit in [0, MAX_ITEMS + 1] {
        assert_eq!(
            list(limit, "").validate("test-service"),
            Err(invalid()),
            "limit {limit}"
        );
    }
    let longest = "c".repeat(4096);
    for cursor in ["page-2", longest.as_str()] {
        list(1, cursor).validate("test-service").unwrap();
    }
    let too_long = "c".repeat(4097);
    for cursor in ["bad cursor", too_long.as_str()] {
        assert_eq!(list(1, cursor).validate("test-service"), Err(invalid()));
    }
}

#[test]
fn inspect_list_results_stay_within_limit_and_scope() {
    let in_scope = InspectResult {
        items: vec![item()],
        next_cursor: "page-2".into(),
        state: String::new(),
    };
    in_scope.validate(&list(1, ""), "test-service").unwrap();
    let mut two = in_scope.clone();
    two.items.push(item());
    two.validate(&list(2, ""), "test-service").unwrap();
    assert_eq!(two.validate(&list(1, ""), "test-service"), Err(invalid()));

    // The item's scope is admitted by the context but is not the listed one.
    let mut request = list(1, "");
    request.context.scopes.push(scope("workspace", "ws-1"));
    let mut other = in_scope;
    other.items[0].reference.as_mut().unwrap().scope = scope("workspace", "ws-1");
    assert_eq!(other.validate(&request, "test-service"), Err(invalid()));
}

fn rejected_receipt(completion: Completion, items: Vec<ItemState>) -> Receipt {
    Receipt {
        request_id: "req-1".into(),
        admission: Admission::Rejected,
        completion,
        visibility: Visibility::NotApplicable,
        items: items
            .into_iter()
            .map(|state| ItemOutcome {
                reference: Some(reference()),
                state,
                reason: Some(ErrorKind::Rejected),
            })
            .collect(),
        forget_coverage: None,
    }
}

#[test]
fn rejected_receipts_report_no_progress_and_no_applied_item() {
    let check = |receipt: Receipt| receipt.validate(&context(), "req-1", "test-service");
    for completion in [Completion::Failed, Completion::Unknown] {
        check(rejected_receipt(completion, vec![])).unwrap();
    }
    check(rejected_receipt(
        Completion::Failed,
        vec![ItemState::Skipped, ItemState::Failed],
    ))
    .unwrap();
    for completion in [
        Completion::Pending,
        Completion::Running,
        Completion::Complete,
        Completion::Partial,
    ] {
        assert_eq!(
            check(rejected_receipt(completion, vec![])),
            Err(invalid()),
            "{completion:?}"
        );
    }
    assert_eq!(
        check(rejected_receipt(
            Completion::Failed,
            vec![ItemState::Skipped, ItemState::Applied],
        )),
        Err(invalid())
    );
}
