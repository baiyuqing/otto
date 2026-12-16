//! `otto workflow`: submit, inspect, decide and stop workflow runs from the
//! shell. It reads and writes `~/.otto/workflow-runs.db` directly; a TUI, a
//! REPL or `otto serve` open on the same workspace drives the runs.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use otto_workflow::driver::{Service, Submit, SystemClock};
use otto_workflow::store::Submitted;

const USAGE: &str = "usage: otto workflow [--cwd PATH] COMMAND
  list                                  list runs of this workspace
  templates                             list definitions in .otto/workflows
  validate NAME|--file PATH             check a definition without running it
  submit NAME|--file PATH [-p KEY=VALUE]... [--idempotency-key KEY]
  get RUN_ID                            show a run and its steps
  decide RUN_ID STEP approve|reject|retry|skip|fail [--expected-revision N]
  stop RUN_ID [--expected-revision N]
A TUI, REPL or `otto serve` open on the workspace runs submitted workflows.";

// SECTION: parse

/// A parsed `otto workflow` invocation.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    List,
    Templates,
    Validate(Source),
    Submit {
        source: Source,
        parameters: BTreeMap<String, String>,
        idempotency_key: String,
    },
    Get(String),
    Decide {
        run: String,
        step: String,
        decision: String,
        expected_revision: Option<i64>,
    },
    Stop {
        run: String,
        expected_revision: Option<i64>,
    },
}

/// Where a definition comes from.
#[derive(Debug, PartialEq, Eq)]
enum Source {
    Named(String),
    File(String),
}

/// Splits `--cwd PATH` off and parses the rest.
fn parse(args: &[String]) -> Result<(String, Command), String> {
    let mut cwd = ".".to_string();
    let mut rest: Vec<String> = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--cwd" {
            cwd = iter
                .next()
                .filter(|v| !v.is_empty())
                .ok_or("--cwd needs a path")?
                .clone();
        } else {
            rest.push(arg.clone());
        }
    }
    let (name, tail) = rest.split_first().ok_or("missing command")?;
    let command = match name.as_str() {
        "list" if tail.is_empty() => Command::List,
        "templates" if tail.is_empty() => Command::Templates,
        "validate" => Command::Validate(parse_source(tail)?.0),
        "submit" => {
            let (source, extra) = parse_source(tail)?;
            let mut parameters = BTreeMap::new();
            let mut idempotency_key = String::new();
            let mut extra = extra.iter();
            while let Some(flag) = extra.next() {
                let value = extra
                    .next()
                    .ok_or_else(|| format!("{flag} needs a value"))?;
                match flag.as_str() {
                    "-p" | "--parameter" => {
                        let (key, value) =
                            value.split_once('=').ok_or("a parameter is KEY=VALUE")?;
                        parameters.insert(key.to_string(), value.to_string());
                    }
                    "--idempotency-key" => idempotency_key = value.clone(),
                    _ => return Err(format!("unknown option {flag}")),
                }
            }
            Command::Submit {
                source,
                parameters,
                idempotency_key,
            }
        }
        "get" => match tail {
            [run] => Command::Get(run.clone()),
            _ => return Err("get takes one run id".into()),
        },
        "decide" => {
            let (positional, expected_revision) = split_revision(tail)?;
            match positional.as_slice() {
                [run, step, decision] => Command::Decide {
                    run: run.clone(),
                    step: step.clone(),
                    decision: decision.clone(),
                    expected_revision,
                },
                _ => return Err("decide takes RUN_ID STEP DECISION".into()),
            }
        }
        "stop" => {
            let (positional, expected_revision) = split_revision(tail)?;
            match positional.as_slice() {
                [run] => Command::Stop {
                    run: run.clone(),
                    expected_revision,
                },
                _ => return Err("stop takes one run id".into()),
            }
        }
        other => return Err(format!("unknown command {other:?}")),
    };
    Ok((cwd, command))
}

/// `NAME` or `--file PATH`, and the arguments after it.
fn parse_source(args: &[String]) -> Result<(Source, &[String]), String> {
    match args {
        [flag, path, rest @ ..] if flag == "--file" => Ok((Source::File(path.clone()), rest)),
        [name, rest @ ..] if !name.starts_with('-') => Ok((Source::Named(name.clone()), rest)),
        _ => Err("give a definition NAME or --file PATH".into()),
    }
}

/// Removes `--expected-revision N` from `args`.
fn split_revision(args: &[String]) -> Result<(Vec<String>, Option<i64>), String> {
    let mut positional = Vec::new();
    let mut revision = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--expected-revision" {
            let value = iter.next().ok_or("--expected-revision needs a number")?;
            revision = Some(
                value
                    .parse()
                    .map_err(|_| "--expected-revision needs a number")?,
            );
        } else {
            positional.push(arg.clone());
        }
    }
    Ok((positional, revision))
}

// SECTION: commands

/// Runs `otto workflow ARGS`. `lookup` is the process environment, for `$HOME`.
pub fn run(
    args: &[String],
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
    lookup: &otto_assembly::startup::EnvironmentLookup,
) -> i32 {
    if matches!(
        args.first().map(String::as_str),
        None | Some("-h" | "--help" | "help")
    ) {
        let _ = writeln!(stdout, "{USAGE}");
        return 0;
    }
    let (cwd, command) = match parse(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            let _ = writeln!(stderr, "otto workflow: {message}\n{USAGE}");
            return 2;
        }
    };
    let workspace = match otto_fs::canonical_directory(Path::new(&cwd)) {
        Ok(path) => path.to_string_lossy().into_owned(),
        Err(error) => {
            let _ = writeln!(stderr, "otto workflow: resolve --cwd: {error}");
            return 1;
        }
    };
    match execute(&workspace, command, lookup, stdout) {
        Ok(()) => 0,
        Err((code, message)) => {
            let _ = writeln!(stderr, "otto workflow: {message}");
            code
        }
    }
}

type Failure = (i32, String);

fn load(workspace: &str, source: &Source) -> Result<otto_workflow::validate::Bundle, Failure> {
    match source {
        Source::Named(name) => otto_workflow::catalog::load_named(workspace, name),
        Source::File(path) => {
            let metadata = std::fs::metadata(path).map_err(|e| (1, format!("{path}: {e}")))?;
            if metadata.len() > otto_workflow::spec::MAX_DOCUMENT_BYTES as u64 {
                return Err((1, format!("{path}: definition is too large")));
            }
            let text = std::fs::read_to_string(path).map_err(|e| (1, format!("{path}: {e}")))?;
            otto_workflow::catalog::load_text(workspace, &text)
        }
    }
    .map_err(|message| (1, message))
}

fn service(
    workspace: &str,
    lookup: &otto_assembly::startup::EnvironmentLookup,
) -> Result<Service, Failure> {
    let home = otto_assembly::startup::resolve_home(lookup).map_err(|e| (1, e))?;
    let storage = otto_assembly::storage::Storage::default();
    let store = storage
        .workflow(&Path::new(&home).join(".otto/workflow-runs.db"))
        .map_err(|error| (1, error.to_string()))?;
    Ok(Service {
        store,
        clock: Arc::new(SystemClock),
        workspace: workspace.to_string(),
        owner: format!("cli-{}", std::process::id()),
    })
}

fn store_failure(error: otto_workflow::store::Error) -> Failure {
    let code = match error {
        otto_workflow::store::Error::NotFound => 4,
        otto_workflow::store::Error::Conflict(_) | otto_workflow::store::Error::Owned => 3,
        otto_workflow::store::Error::Storage(_) => 1,
    };
    (code, error.to_string())
}

fn execute(
    workspace: &str,
    command: Command,
    lookup: &otto_assembly::startup::EnvironmentLookup,
    stdout: &mut dyn Write,
) -> Result<(), Failure> {
    use otto_workflow::tools::format_run;
    match command {
        Command::Templates => {
            for name in otto_workflow::catalog::names(workspace) {
                let _ = writeln!(stdout, "{name}");
            }
        }
        Command::Validate(source) => {
            let bundle = load(workspace, &source)?;
            otto_workflow::validate::validate(&bundle)
                .map_err(|errors| (1, format!("invalid workflow:\n  {}", errors.join("\n  "))))?;
            let _ = writeln!(stdout, "{} is valid", bundle.document.metadata.name);
        }
        Command::Submit {
            source,
            parameters,
            idempotency_key,
        } => {
            let bundle = load(workspace, &source)?;
            let submitted = service(workspace, lookup)?
                .submit(Submit {
                    bundle,
                    parameters,
                    idempotency_key,
                })
                .map_err(store_failure)?;
            let prefix = match &submitted {
                Submitted::Created(_) => "submitted",
                Submitted::Existing(_) => "already submitted with this key",
            };
            let _ = writeln!(stdout, "{prefix}: {}", format_run(submitted.run(), false));
        }
        Command::List => {
            for run in service(workspace, lookup)?
                .list(100)
                .map_err(store_failure)?
            {
                let _ = writeln!(stdout, "{}", format_run(&run, false));
            }
        }
        Command::Get(id) => {
            let run = service(workspace, lookup)?
                .get(&id)
                .map_err(store_failure)?;
            let _ = writeln!(stdout, "{}", format_run(&run, true));
        }
        Command::Decide {
            run,
            step,
            decision,
            expected_revision,
        } => {
            let decision = otto_workflow::tools::parse_decision(&decision).ok_or((
                2,
                "decision must be approve, reject, retry, skip or fail".to_string(),
            ))?;
            let run = service(workspace, lookup)?
                .decide(&run, &step, decision, expected_revision)
                .map_err(store_failure)?;
            let _ = writeln!(stdout, "{}", format_run(&run, true));
        }
        Command::Stop {
            run,
            expected_revision,
        } => {
            let run = service(workspace, lookup)?
                .stop(&run, expected_revision)
                .map_err(store_failure)?;
            let _ = writeln!(stdout, "{}", format_run(&run, false));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
