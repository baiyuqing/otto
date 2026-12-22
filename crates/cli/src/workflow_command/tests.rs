use super::*;

fn args(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_string).collect()
}

#[test]
fn parses_every_command() {
    assert_eq!(parse(&args("list")).unwrap(), (".".into(), Command::List));
    assert_eq!(
        parse(&args(
            "--cwd /w submit deploy -p env=prod --idempotency-key k1"
        ))
        .unwrap(),
        (
            "/w".into(),
            Command::Submit {
                source: Source::Named("deploy".into()),
                parameters: BTreeMap::from([("env".into(), "prod".into())]),
                idempotency_key: "k1".into(),
            }
        )
    );
    assert_eq!(
        parse(&args("validate --file flow.yaml")).unwrap().1,
        Command::Validate(Source::File("flow.yaml".into()))
    );
    assert_eq!(
        parse(&args("decide r1 main.gate approve --expected-revision 4"))
            .unwrap()
            .1,
        Command::Decide {
            run: "r1".into(),
            step: "main.gate".into(),
            decision: "approve".into(),
            expected_revision: Some(4),
        }
    );
    for bad in [
        "",
        "get",
        "decide r1",
        "submit",
        "submit x -p novalue",
        "stop r1 --expected-revision x",
        "frob",
    ] {
        assert!(parse(&args(bad)).is_err(), "{bad:?}");
    }
}

#[test]
fn workflow_listing_commands_reject_positional_arguments() {
    for command in ["list", "templates"] {
        assert!(parse(&args(&format!("{command} unexpected"))).is_err());
    }
}

#[test]
fn workflow_sources_reject_options_in_place_of_a_definition() {
    for command in ["validate", "submit"] {
        for option in ["--file", "--unknown"] {
            assert_eq!(
                parse(&args(&format!("{command} {option}"))).unwrap_err(),
                "give a definition NAME or --file PATH"
            );
        }
    }
}

#[test]
fn submit_is_idempotent_and_get_reports_the_run() {
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let directory = workspace.path().join(".otto/workflows");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(
        directory.join("gate.yaml"),
        "apiVersion: otto.dev/v1alpha1
kind: Workflow
metadata: { name: gate }
spec:
  entrypoint: wait
  templates:
  - name: wait
    suspend: {}
",
    )
    .unwrap();
    let lookup = otto_assembly::startup::EnvironmentLookup::from([(
        "HOME".to_string(),
        home.path().to_string_lossy().into_owned(),
    )]);
    let cwd = workspace.path().to_string_lossy().into_owned();
    let call = |text: &str| {
        let mut command = vec!["--cwd".to_string(), cwd.clone()];
        command.extend(args(text));
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(&command, &mut out, &mut err, &lookup);
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    };
    assert_eq!(call("templates").1.trim(), "gate");
    assert_eq!(call("validate gate").0, 0);
    let (code, first, _) = call("submit gate --idempotency-key once");
    assert_eq!(code, 0);
    let id = first.split_whitespace().nth(1).unwrap().to_string();
    let (_, again, _) = call("submit gate --idempotency-key once");
    assert!(again.starts_with("already submitted"), "{again}");
    assert!(again.contains(&id));
    let (code, shown, _) = call(&format!("get {id}"));
    assert_eq!(code, 0);
    assert!(shown.contains("status=running"), "{shown}");
    assert_eq!(call("get missing").0, 4);
    assert_eq!(call(&format!("stop {id} --expected-revision 99")).0, 3);
    assert_eq!(call(&format!("stop {id}")).0, 0);
}

#[test]
fn a_definition_file_is_limited_to_the_maximum_document_size() {
    let workspace = tempfile::tempdir().unwrap();
    let path = workspace.path().join("definition.yaml");
    let limit = otto_workflow::spec::MAX_DOCUMENT_BYTES;
    for (length, too_large) in [(1, false), (limit, false), (limit + 1, true)] {
        std::fs::write(&path, "#".repeat(length)).unwrap();
        let source = Source::File(path.to_string_lossy().into_owned());
        // A document that holds only a comment is refused by the parser.
        let (code, message) = load(workspace.path().to_str().unwrap(), &source)
            .err()
            .expect("an empty definition is invalid");
        assert_eq!(code, 1);
        assert_eq!(
            message.contains("definition is too large"),
            too_large,
            "{length} bytes: {message}"
        );
    }
}
