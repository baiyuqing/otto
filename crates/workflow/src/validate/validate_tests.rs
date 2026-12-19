//! Boundary and error-message tests of `validate`: each test asserts the
//! exact sorted error list that `validate` returns.

use super::*;

const HEAD: &str = "apiVersion: otto.dev/v1alpha1\nkind: Workflow\nmetadata: { name: t }\nspec:\n";

fn document(spec: &str) -> Document {
    crate::spec::parse(&format!("{HEAD}{spec}")).unwrap()
}

fn bundle(spec: &str) -> Bundle {
    Bundle {
        document: document(spec),
        refs: BTreeMap::new(),
    }
}

fn errors(bundle: &Bundle) -> Vec<String> {
    validate(bundle).err().unwrap_or_default()
}

fn check(spec: &str) -> Vec<String> {
    errors(&bundle(spec))
}

fn library(name: &str, templates: &str) -> Document {
    crate::spec::parse(&format!(
        "apiVersion: otto.dev/v1alpha1\nkind: WorkflowTemplate\nmetadata: {{ name: {name} }}\nspec:\n  templates:\n{templates}"
    ))
    .unwrap()
}

/// A workflow whose entrypoint `main` is the given template body.
fn main_template(body: &str) -> Vec<String> {
    check(&format!(
        "  entrypoint: main\n  templates:\n  - name: main\n{body}  - name: work\n    suspend: {{}}\n"
    ))
}

#[test]
fn valid_name_accepts_one_to_63_letters_digits_dashes_and_underscores() {
    assert!(valid_name("a"));
    assert!(valid_name("a_b-C9"));
    assert!(valid_name(&"a".repeat(63)));
    assert!(!valid_name(""));
    assert!(!valid_name(&"a".repeat(64)));
    assert!(!valid_name("a.b"));
    assert!(!valid_name("a b"));
}

#[test]
fn valid_tool_name_accepts_one_to_128_letters_digits_dashes_and_underscores() {
    assert!(valid_tool_name("bash"));
    assert!(valid_tool_name("mcp__chat__post-message"));
    assert!(valid_tool_name(&"a".repeat(128)));
    assert!(!valid_tool_name(""));
    assert!(!valid_tool_name(&"a".repeat(129)));
    assert!(!valid_tool_name("web.fetch"));
}

#[test]
fn reports_an_invalid_metadata_and_tool_name() {
    let mut b = bundle(
        "  entrypoint: main\n  templates:\n  - name: main\n    tool: { name: 'bad.name' }\n",
    );
    b.document.metadata.name = "bad name".into();
    assert_eq!(
        errors(&b),
        vec![
            "metadata.name \"bad name\" must be 1-63 letters, digits, '-' or '_'".to_string(),
            "template main: tool.name \"bad.name\" is invalid".to_string(),
        ]
    );
}

#[test]
fn checks_recursion_reachable_from_on_exit() {
    let spec = "  entrypoint: main\n  onExit: loop\n  templates:\n  - name: main\n    suspend: {}\n  - name: loop\n    steps: [[{ name: again, template: loop }]]\n";
    assert_eq!(
        check(spec),
        vec!["template \"loop\" calls itself".to_string()]
    );
}

#[test]
fn checks_recursion_through_a_dag() {
    let body = "    dag:\n      tasks:\n      - { name: a, template: main }\n";
    assert_eq!(
        main_template(body),
        vec!["template \"main\" calls itself".to_string()]
    );
}

#[test]
fn active_deadline_seconds_must_be_between_1_and_604800() {
    let message = vec!["spec.activeDeadlineSeconds must be between 1 s and 7 days".to_string()];
    let spec = |seconds: u64| {
        format!(
            "  entrypoint: main\n  activeDeadlineSeconds: {seconds}\n  templates:\n  - name: main\n    suspend: {{}}\n"
        )
    };
    assert_eq!(check(&spec(0)), message);
    assert_eq!(check(&spec(1)), Vec::<String>::new());
    assert_eq!(check(&spec(604_800)), Vec::<String>::new());
    assert_eq!(check(&spec(604_801)), message);
}

#[test]
fn accepts_200_templates_and_rejects_201() {
    let spec = |count: usize| {
        let mut text = String::from("  entrypoint: t0\n  templates:\n");
        for index in 0..count {
            text.push_str(&format!("  - {{ name: t{index}, suspend: {{}} }}\n"));
        }
        text
    };
    assert_eq!(check(&spec(MAX_TEMPLATES)), Vec::<String>::new());
    assert_eq!(
        check(&spec(MAX_TEMPLATES + 1)),
        vec!["more than 200 templates".to_string()]
    );
}

#[test]
fn agent_prompt_may_be_64_kib() {
    let mut b =
        bundle("  entrypoint: main\n  templates:\n  - name: main\n    agent: { prompt: x }\n");
    b.document.spec.templates[0].agent.as_mut().unwrap().prompt = "a".repeat(64 * 1024);
    assert_eq!(errors(&b), Vec::<String>::new());
    b.document.spec.templates[0].agent.as_mut().unwrap().prompt = "a".repeat(64 * 1024 + 1);
    assert_eq!(
        errors(&b),
        vec!["template main: agent.prompt is larger than 64 KiB".to_string()]
    );
}

#[test]
fn agent_name_is_optional_but_must_be_valid_when_set() {
    assert_eq!(
        main_template("    agent: { prompt: review }\n"),
        Vec::<String>::new()
    );
    assert_eq!(
        main_template("    agent: { name: reviewer, prompt: review }\n"),
        Vec::<String>::new()
    );
    assert_eq!(
        main_template("    agent: { name: 'bad name', prompt: review }\n"),
        vec!["template main: agent.name \"bad name\" is invalid".to_string()]
    );
}

#[test]
fn tool_arguments_may_serialize_to_64_kib() {
    let mut b =
        bundle("  entrypoint: main\n  templates:\n  - name: main\n    tool: { name: bash }\n");
    let set = |b: &mut Bundle, length: usize| {
        let arguments = serde_json::json!({ "command": "a".repeat(length) });
        b.document.spec.templates[0]
            .tool
            .as_mut()
            .unwrap()
            .arguments = arguments;
        errors(b)
    };
    // `{"command":"` and `"}` are 14 bytes of the serialized text.
    assert_eq!(
        serde_json::to_string(&serde_json::json!({ "command": "a".repeat(65_522) }))
            .unwrap()
            .len(),
        64 * 1024
    );
    assert_eq!(set(&mut b, 65_522), Vec::<String>::new());
    assert_eq!(
        set(&mut b, 65_523),
        vec!["template main: tool.arguments are larger than 64 KiB".to_string()]
    );
}

#[test]
fn timeout_applies_only_to_agent_and_tool_templates() {
    let message = vec!["template main: timeout applies to agent and tool templates".to_string()];
    assert_eq!(
        main_template("    timeout: 30s\n    suspend: {}\n"),
        message
    );
    assert_eq!(
        main_template(
            "    timeout: 30s\n    dag:\n      tasks:\n      - { name: a, template: work }\n"
        ),
        message
    );
    assert_eq!(
        main_template("    timeout: 30s\n    tool: { name: bash }\n"),
        Vec::<String>::new()
    );
}

#[test]
fn parallelism_is_accepted_on_dag_and_steps_templates() {
    assert_eq!(
        main_template(
            "    parallelism: 2\n    dag:\n      tasks:\n      - { name: a, template: work }\n"
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        main_template("    parallelism: 2\n    steps: [[{ name: a, template: work }]]\n"),
        Vec::<String>::new()
    );
    assert_eq!(
        main_template("    parallelism: 2\n    tool: { name: bash }\n"),
        vec!["template main: parallelism applies to dag and steps templates".to_string()]
    );
}

#[test]
fn output_parameter_needs_a_json_path() {
    assert_eq!(
        main_template(
            "    tool: { name: bash }\n    outputs: { parameters: [{ name: out, valueFrom: { jsonPath: ' ' } }] }\n"
        ),
        vec![
            "template main: output parameter \"out\" needs a name and valueFrom.jsonPath"
                .to_string()
        ]
    );
    assert_eq!(
        main_template(
            "    tool: { name: bash }\n    outputs: { parameters: [{ name: out, valueFrom: { jsonPath: id } }] }\n"
        ),
        Vec::<String>::new()
    );
}

#[test]
fn dependencies_alone_are_accepted_and_with_depends_rejected() {
    let dag = |extra: &str| {
        main_template(&format!(
            "    dag:\n      tasks:\n      - {{ name: a, template: work }}\n      - {{ name: b, template: work, dependencies: [a]{extra} }}\n"
        ))
    };
    assert_eq!(dag(""), Vec::<String>::new());
    assert_eq!(
        dag(", depends: a"),
        vec!["template main task b: use depends or dependencies, not both".to_string()]
    );
}

#[test]
fn steps_and_each_steps_group_must_not_be_empty() {
    let message = vec!["template main: steps groups must not be empty".to_string()];
    assert_eq!(main_template("    steps: []\n"), message);
    assert_eq!(main_template("    steps: [[]]\n"), message);
    assert_eq!(
        main_template("    steps: [[{ name: a, template: work }], []]\n"),
        message
    );
}

#[test]
fn accepts_200_children_and_rejects_201() {
    let dag = |count: usize| {
        let mut body = String::from("    dag:\n      tasks:\n");
        for index in 0..count {
            body.push_str(&format!("      - {{ name: c{index}, template: work }}\n"));
        }
        main_template(&body)
    };
    assert_eq!(dag(MAX_CHILDREN), Vec::<String>::new());
    assert_eq!(
        dag(MAX_CHILDREN + 1),
        vec!["template main: more than 200 children".to_string()]
    );
}

#[test]
fn a_child_sets_exactly_one_of_template_or_template_ref() {
    let mut b = bundle(
        "  entrypoint: main\n  templates:\n  - name: main\n    steps: [[{ name: a, template: work, templateRef: { name: lib, template: hello } }]]\n  - name: work\n    suspend: {}\n",
    );
    b.refs.insert(
        "lib".into(),
        library("lib", "  - name: hello\n    suspend: {}\n"),
    );
    assert_eq!(
        errors(&b),
        vec!["template main child a: set exactly one of template or templateRef".to_string()]
    );
    assert_eq!(
        main_template("    steps: [[{ name: a }]]\n"),
        vec![
            "template main child a: names no known template".to_string(),
            "template main child a: set exactly one of template or templateRef".to_string(),
        ]
    );
}

#[test]
fn accepts_1000_items_and_rejects_1001() {
    let items = |count: usize| {
        let list: Vec<String> = (0..count).map(|n| n.to_string()).collect();
        main_template(&format!(
            "    steps: [[{{ name: a, template: work, withItems: [{}] }}]]\n",
            list.join(", ")
        ))
    };
    assert_eq!(items(MAX_ITEMS), Vec::<String>::new());
    assert_eq!(
        items(MAX_ITEMS + 1),
        vec!["template main child a: more than 1000 items".to_string()]
    );
}

#[test]
fn with_param_placeholders_are_checked() {
    assert_eq!(
        main_template(
            "    steps: [[{ name: a, template: work, withParam: '{{workflow.parameters.list}}' }]]\n"
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        main_template(
            "    steps: [[{ name: a, template: work, withParam: '{{secrets.list}}' }]]\n"
        ),
        vec!["template main child a withParam: unknown variable {{secrets.list}}".to_string()]
    );
}

fn with_argument(parameter: &str) -> Vec<String> {
    check(&format!(
        "  entrypoint: main\n  arguments: {{ parameters: [{parameter}] }}\n  templates:\n  - name: main\n    suspend: {{}}\n"
    ))
}

#[test]
fn workflow_arguments_are_checked_by_name_and_enum() {
    assert_eq!(
        with_argument("{ name: 'bad name', value: a }"),
        vec!["spec.arguments: parameter name \"bad name\" is invalid".to_string()]
    );
    assert_eq!(
        with_argument("{ name: mode, value: c, enum: [a, b] }"),
        vec!["spec.arguments: parameter \"mode\" value is not one of its enum".to_string()]
    );
    assert_eq!(
        with_argument("{ name: mode, default: c, enum: [a, b] }"),
        vec!["spec.arguments: parameter \"mode\" value is not one of its enum".to_string()]
    );
    assert_eq!(
        with_argument("{ name: mode, value: b, enum: [a, b] }"),
        Vec::<String>::new()
    );
    // An empty enum allows any value.
    assert_eq!(
        with_argument("{ name: mode, value: c }"),
        Vec::<String>::new()
    );
    // A value with a placeholder is only known at run time.
    assert_eq!(
        with_argument("{ name: mode, value: '{{workflow.uid}}', enum: [a, b] }"),
        Vec::<String>::new()
    );
}

#[test]
fn retry_limit_may_be_20() {
    let spec = |limit: u32| {
        format!(
            "  entrypoint: main\n  retryStrategy: {{ limit: {limit} }}\n  templates:\n  - name: main\n    suspend: {{}}\n"
        )
    };
    assert_eq!(check(&spec(MAX_RETRY_LIMIT)), Vec::<String>::new());
    assert_eq!(
        check(&spec(MAX_RETRY_LIMIT + 1)),
        vec!["spec.retryStrategy: limit is above 20".to_string()]
    );
}
