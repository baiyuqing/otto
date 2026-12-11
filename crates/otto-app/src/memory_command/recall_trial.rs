//! Read-only command path, separate from the live memory service.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::Write;
use std::path::Path;

use otto_core::config::resolve_memory;

use crate::run::{fail, load_config_for, resolve_home_for};

const CONFIG_UNAVAILABLE: &str = "memory recall-trial: configuration is invalid or unavailable";
const UNAVAILABLE: &str = "memory recall-trial: built-in memory store is unavailable";

// The implicit user config may genuinely be absent. Do not interpret a
// dangling config link, unreadable location, or non-regular file as defaults.
fn user_config_exists(home: &Path) -> Result<bool, ()> {
    let mut path = home.to_path_buf();
    for (part, directory) in [(".config", true), ("otto", true), ("config.toml", false)] {
        path.push(part);
        match path.symlink_metadata() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Ok(_) => {
                let target = path.metadata().map_err(|_| ())?;
                if !(if directory {
                    target.is_dir()
                } else {
                    target.is_file()
                }) {
                    return Err(());
                }
            }
            Err(_) => return Err(()),
        }
    }
    Ok(true)
}

/// Dispatch target shared by the binary (before Tokio) and the CLI library.
#[doc(hidden)]
pub fn run(
    has_arguments: bool,
    home: Option<&OsStr>,
    stdout: &mut (dyn Write + Send),
    stderr: &mut (dyn Write + Send),
) -> i32 {
    if has_arguments {
        let _ = writeln!(stderr, "usage: otto memory recall-trial");
        return 2;
    }
    let mut environment = HashMap::new();
    if let Some(home) = home {
        let Some(home) = home.to_str() else {
            return fail(stderr, CONFIG_UNAVAILABLE);
        };
        environment.insert("HOME".into(), home.into());
    }
    let Ok(home) = resolve_home_for(&environment) else {
        return fail(stderr, CONFIG_UNAVAILABLE);
    };
    let Ok(explicit) = user_config_exists(Path::new(&home)) else {
        return fail(stderr, CONFIG_UNAVAILABLE);
    };
    let Ok((_, file)) = load_config_for("", explicit, &home) else {
        return fail(stderr, CONFIG_UNAVAILABLE);
    };
    environment.insert("HOME".into(), home);
    let Ok(config) = resolve_memory(&file, &environment) else {
        return fail(stderr, CONFIG_UNAVAILABLE);
    };
    if !config.enabled {
        return fail(stderr, "memory recall-trial: memory is disabled");
    }
    if config.plugin_package().is_some() {
        return fail(
            stderr,
            "memory recall-trial: plugin backends are not supported",
        );
    }
    if config.backend != "files" || config.require_encryption {
        return fail(stderr, UNAVAILABLE);
    }
    let Ok(report) = otto_runtime::memory::recall_trial(
        Path::new(&config.dir),
        config.max_results,
        config.recall_tokens,
    ) else {
        return fail(stderr, UNAVAILABLE);
    };
    // Serialize before touching stdout so an evaluation or serialization error
    // cannot print a partial report or an underlying error's details.
    let Ok(mut bytes) = serde_json::to_vec(&report) else {
        return fail(stderr, UNAVAILABLE);
    };
    bytes.push(b'\n');
    if stdout
        .write_all(&bytes)
        .and_then(|()| stdout.flush())
        .is_err()
    {
        return fail(stderr, "memory recall-trial: could not write report");
    }
    0
}
