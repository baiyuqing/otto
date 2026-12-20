//! The `skill` tool's size limit for a file inside a skill directory.
//!
//! The limit is the file tools' [`MAX_READ_FILE_BYTES`]. The files are sparse:
//! only their first line occupies disk blocks, the rest reads as NUL bytes.

use std::path::PathBuf;

use super::*;
use otto_tool::testutil::run;

/// The first line of every sibling file. The tool's output cap is this
/// length, so the result shows these bytes and counts the rest as omitted.
const HEAD: &str = "first line\n";

/// A catalog with one skill, `big`, holding `data.bin` of `size` bytes.
fn tool_with_sibling_file(root: &Path, size: u64) -> SkillTool {
    let directory: PathBuf = root.join("big");
    std::fs::create_dir(&directory).expect("creatable");
    std::fs::write(
        directory.join("SKILL.md"),
        "---\nname: big\ndescription: d\n---\nbody\n",
    )
    .expect("writable");
    let data = directory.join("data.bin");
    std::fs::write(&data, HEAD).expect("writable");
    std::fs::OpenOptions::new()
        .write(true)
        .open(&data)
        .expect("the file is writable")
        .set_len(size)
        .expect("the file is resizable");
    let (catalog, warnings) = Catalog::discover(&[root.to_path_buf()]);
    assert!(warnings.is_empty(), "{warnings:?}");
    SkillTool::new(catalog, HEAD.len())
}

#[tokio::test]
async fn a_skill_file_of_exactly_the_read_limit_is_returned_in_full() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let tool = tool_with_sibling_file(root.path(), MAX_READ_FILE_BYTES);

    let result = run(&tool, r#"{"name":"big","file":"data.bin"}"#).await;

    assert!(!result.is_error, "{result:?}");
    assert_eq!(
        result.content,
        format!(
            "{HEAD}\n[truncated: {} bytes omitted]",
            MAX_READ_FILE_BYTES - HEAD.len() as u64
        )
    );
}

#[tokio::test]
async fn a_skill_file_one_byte_over_the_read_limit_is_refused() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let tool = tool_with_sibling_file(root.path(), MAX_READ_FILE_BYTES + 1);

    let result = run(&tool, r#"{"name":"big","file":"data.bin"}"#).await;

    assert!(result.is_error, "{result:?}");
    assert_eq!(
        result.content,
        format!(
            "file is too large ({} bytes); maximum readable size is {MAX_READ_FILE_BYTES} bytes",
            MAX_READ_FILE_BYTES + 1
        )
    );
}
