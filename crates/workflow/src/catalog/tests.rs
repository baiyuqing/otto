use super::*;

const LIB: &str = "apiVersion: otto.dev/v1alpha1
kind: WorkflowTemplate
metadata: { name: lib }
spec:
  templates:
  - name: gate
    suspend: {}
";

const MAIN: &str = "apiVersion: otto.dev/v1alpha1
kind: Workflow
metadata: { name: main }
spec:
  entrypoint: s
  templates:
  - name: s
    steps: [[{ name: g, templateRef: { name: lib, template: gate } }]]
";

fn workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(DIRECTORY)).unwrap();
    dir
}

#[test]
fn loads_a_named_definition_and_snapshots_its_template_refs() {
    let dir = workspace();
    let root = dir.path().join(DIRECTORY);
    std::fs::write(root.join("lib.yaml"), LIB).unwrap();
    std::fs::write(root.join("main.yml"), MAIN).unwrap();
    let ws = dir.path().to_str().unwrap();
    let bundle = load_named(ws, "main").unwrap();
    assert!(bundle.refs.contains_key("lib"));
    crate::validate::validate(&bundle).unwrap();
    assert_eq!(names(ws), ["lib", "main"]);
}

#[test]
fn refuses_bad_names_missing_refs_and_links_out_of_the_directory() {
    let dir = workspace();
    let ws = dir.path().to_str().unwrap();
    assert!(load_named(ws, "../secret").is_err());
    assert!(
        load_text(ws, MAIN)
            .unwrap_err()
            .contains("templateRef \"lib\"")
    );

    let outside = dir.path().join("outside.yaml");
    std::fs::write(&outside, LIB).unwrap();
    std::os::unix::fs::symlink(&outside, dir.path().join(DIRECTORY).join("lib.yaml")).unwrap();
    assert!(
        load_named(ws, "lib").is_err(),
        "a symbolic link is not followed"
    );
}

#[test]
fn a_template_file_must_declare_its_own_name() {
    let dir = workspace();
    std::fs::write(
        dir.path().join(DIRECTORY).join("lib.yaml"),
        LIB.replace("name: lib", "name: other"),
    )
    .unwrap();
    let error = load_text(dir.path().to_str().unwrap(), MAIN).unwrap_err();
    assert!(error.contains("declares metadata.name"), "{error}");
}
