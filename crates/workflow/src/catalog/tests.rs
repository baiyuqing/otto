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

fn open_root(dir: &tempfile::TempDir) -> Root {
    Root::open(&dir.path().join(DIRECTORY)).unwrap()
}

#[test]
fn a_file_of_exactly_the_document_limit_is_read_whole() {
    let dir = workspace();
    let text = "a".repeat(MAX_DOCUMENT_BYTES);
    std::fs::write(dir.path().join(DIRECTORY).join("big.yaml"), &text).unwrap();
    let read = read_bounded(&open_root(&dir), Path::new("big.yaml")).unwrap();
    assert_eq!(read.len(), MAX_DOCUMENT_BYTES);
    assert_eq!(read, text);
}

#[test]
fn a_file_one_byte_over_the_document_limit_is_refused_before_reading() {
    let dir = workspace();
    std::fs::write(
        dir.path().join(DIRECTORY).join("big.yaml"),
        "a".repeat(MAX_DOCUMENT_BYTES + 1),
    )
    .unwrap();
    let error = read_bounded(&open_root(&dir), Path::new("big.yaml")).unwrap_err();
    assert_eq!(error.to_string(), "larger than 256 KiB");
}

#[test]
fn a_directory_with_a_definition_name_is_reported_not_skipped() {
    let dir = workspace();
    std::fs::create_dir(dir.path().join(DIRECTORY).join("main.yaml")).unwrap();
    std::fs::write(dir.path().join(DIRECTORY).join("main.yml"), MAIN).unwrap();
    let error = load_named(dir.path().to_str().unwrap(), "main").unwrap_err();
    assert_eq!(error, "read .otto/workflows/main.yaml: not a regular file");
}

#[test]
fn a_named_pipe_is_refused_without_waiting_for_a_writer() {
    let dir = workspace();
    let fifo = dir.path().join(DIRECTORY).join("pipe.yaml");
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::from_bits_truncate(0o600)).unwrap();
    let root = open_root(&dir);
    let (sender, receiver) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let result = read_bounded(&root, Path::new("pipe.yaml")).map_err(|e| e.to_string());
        let _ = sender.send(result);
    });
    let result = receiver.recv_timeout(std::time::Duration::from_secs(10));
    if result.is_err() {
        // A blocking open waits for a writer: open one so the thread ends.
        drop(std::fs::OpenOptions::new().write(true).open(&fifo));
    }
    reader.join().unwrap();
    assert_eq!(
        result.expect("opening a named pipe must not block"),
        Err("not a regular file".to_string())
    );
}

#[test]
fn a_definition_that_names_itself_in_a_template_ref_reads_no_file() {
    let dir = workspace();
    let text = MAIN.replace("templateRef: { name: lib", "templateRef: { name: main");
    let bundle = load_text(dir.path().to_str().unwrap(), &text).unwrap();
    assert_eq!(bundle.document.metadata.name, "main");
    assert!(bundle.refs.is_empty(), "{:?}", bundle.refs.keys());
}

#[test]
fn template_refs_of_dag_tasks_are_loaded() {
    let dir = workspace();
    std::fs::write(dir.path().join(DIRECTORY).join("lib.yaml"), LIB).unwrap();
    let text = "apiVersion: otto.dev/v1alpha1
kind: Workflow
metadata: { name: main }
spec:
  entrypoint: d
  templates:
  - name: d
    dag: { tasks: [{ name: g, templateRef: { name: lib, template: gate } }] }
";
    let bundle = load_text(dir.path().to_str().unwrap(), text).unwrap();
    assert_eq!(bundle.refs.keys().collect::<Vec<_>>(), ["lib"]);
    assert_eq!(bundle.refs["lib"], crate::spec::parse(LIB).unwrap());
    crate::validate::validate(&bundle).unwrap();
}
