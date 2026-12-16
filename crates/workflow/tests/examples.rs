//! Every shipped example in `examples/workflows/` parses, validates and
//! starts: the examples are documentation, so they must not drift from the
//! engine.

use std::path::Path;

#[test]
fn every_example_validates_and_starts() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/workflows");
    let mut seen = 0;
    for entry in std::fs::read_dir(&directory).expect("examples/workflows exists") {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let bundle = otto_workflow::catalog::load_text("/nonexistent", &text)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        otto_workflow::validate::validate(&bundle)
            .unwrap_or_else(|errors| panic!("{}: {}", path.display(), errors.join("; ")));
        let mut state =
            otto_workflow::engine::init("example", &bundle, &Default::default(), 0).unwrap();
        let commands = otto_workflow::engine::advance(&mut state, &bundle, 0);
        assert!(
            !commands.is_empty(),
            "{}: the first advance starts nothing",
            path.display()
        );
        seen += 1;
    }
    assert!(seen >= 2, "expected the shipped examples, found {seen}");
}
