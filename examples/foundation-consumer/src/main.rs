use otto_core::agent::Event;
use otto_platform::program_status::Reporter;
use otto_session::workspace_key;
use otto_storage::Connection;
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _connection = Connection::open_in_memory()?;
    assert!(!workspace_key(Path::new("."))?.is_empty());

    let mut frame = Vec::new();
    Reporter::default().observe(&mut frame, &Event::AgentStarted);
    assert!(frame.starts_with(b"\x1b]7501;"));
    Ok(())
}
