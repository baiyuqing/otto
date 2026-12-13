use otto_core::model::Block;
use otto_storage::Connection;
use otto_workspace::workspace_key;
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _connection = Connection::open_in_memory()?;
    assert!(!workspace_key(Path::new("."))?.is_empty());
    assert_eq!(otto_fs::clean_go_path("a/./b/../c"), "a/c");
    Block::text("hello").validate()?;
    Ok(())
}
