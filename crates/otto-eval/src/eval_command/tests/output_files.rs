use otto_core::agent::redactor::Redactor;

use crate::eval_command::output_files::OutputDir;

#[test]
fn one_writer_owns_an_output_directory() {
    let directory = tempfile::tempdir().unwrap();
    let first = OutputDir::create(directory.path(), Redactor::new(&[])).unwrap();
    let error = OutputDir::create(directory.path(), Redactor::new(&[]))
        .err()
        .expect("a second writer must be rejected");
    assert!(error.contains("already has a writer"), "{error}");
    drop(first);
    OutputDir::create(directory.path(), Redactor::new(&[]))
        .expect("dropping the owner releases the directory");
}

#[test]
fn snapshot_replacement_leaves_only_the_target_and_writer_lease() {
    let directory = tempfile::tempdir().unwrap();
    let out = OutputDir::create(directory.path(), Redactor::new(&[])).unwrap();
    assert!(out.is_empty_except_writer_lease().unwrap());
    out.write_text("report.md", "first").unwrap();
    out.write_text("report.md", "second").unwrap();
    assert_eq!(
        std::fs::read_to_string(out.path("report.md")).unwrap(),
        "second"
    );
    let names: Vec<_> = std::fs::read_dir(directory.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 2, "target plus writer lease: {names:?}");
}
