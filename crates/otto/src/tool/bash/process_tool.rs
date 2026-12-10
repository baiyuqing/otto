//! Model-facing process entry point. Display text is only for review;
//! execution always uses the caller's exact argument vector.

use super::*;
use otto_core::tool::ToolCall;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProcessArgs {
    program: String,
    args: Vec<String>,
    #[serde(default)]
    timeout_seconds: Option<u64>,
    #[serde(default)]
    return_stdout: bool,
    #[serde(default)]
    sandbox_permissions: SandboxPermissions,
    #[serde(default)]
    sandbox_read_path: String,
    #[serde(default)]
    justification: String,
}

#[derive(Clone)]
pub(crate) struct ProcessTool(BashTool);

pub(crate) const PROCESS_RETRY: (&str, otto_core::model::RetrySafety) =
    (PROCESS_NAME, otto_core::model::RetrySafety::NonIdempotent);

pub fn process_definition() -> ToolDefinition {
    definition(
        PROCESS_NAME,
        &describe(
            "Run one executable directly from the workspace, without implicit shell parsing. \
             Ordinary invocations, including explicit shells, use default sandbox permissions without per-call approval. \
             Existing approval policies apply to classified effects and permission changes",
        ),
        json!({
            "type":"object", "additionalProperties":false, "required":["program","args"],
            "properties":{
                "program":{"type":"string","description":"Executable name or path; not a command line"},
                "args":{"type":"array","items":{"type":"string"},"description":"Literal arguments, excluding the program name"},
                "timeout_seconds":{"type":"integer","minimum":1,"maximum":3600,"description":"Optional execution deadline in seconds; otherwise use the session default"},
                "return_stdout":{"type":"boolean","description":"Include complete bounded stdout if small enough"},
                "sandbox_permissions":{"type":"string","enum":["use_default","require_escalated"],"description":"Request one exact unconfined invocation only if needed"},
                "sandbox_read_path":{"type":"string","description":"Request a persistent read grant for an absolute existing path"},
                "justification":{"type":"string","description":"Short reason for an escalation or read grant"}
            }
        }),
    )
}

impl ProcessTool {
    pub(crate) fn new(tool: BashTool) -> Self {
        Self(tool)
    }

    fn prepare(&self, input: &RawValue) -> Result<(BashTool, Box<RawValue>), ToolResult> {
        let args: ProcessArgs = decode_strict_json(input.get(), &["program", "args"])
            .map_err(|error| self.0.argument_error(&error))?;
        if args.program.trim().is_empty()
            || args.program.starts_with('-')
            || args.program.contains('\0')
            || args.args.iter().any(|word| word.contains('\0'))
            || args
                .timeout_seconds
                .is_some_and(|secs| !(1..=3600).contains(&secs))
        {
            return Err(self
                .0
                .argument_error("invalid executable, argument or timeout"));
        }
        let argv: Vec<String> = std::iter::once(args.program).chain(args.args).collect();
        let review = argv
            .iter()
            .map(|word| quote(word))
            .collect::<Vec<_>>()
            .join(" ");
        let mut tool = self.0.clone();
        // Shell-pattern exclusions do not authorize a new literal argv call.
        tool.excluded = None;
        tool.process_argv = Some(argv);
        if let Some(secs) = args.timeout_seconds {
            tool.timeout = Duration::from_secs(secs);
        }
        let legacy = serde_json::value::to_raw_value(&json!({
            "command":review, "return_stdout":args.return_stdout,
            "sandbox_permissions": match args.sandbox_permissions {
                SandboxPermissions::UseDefault => "use_default",
                SandboxPermissions::RequireEscalated => "require_escalated",
            },
            "sandbox_read_path":args.sandbox_read_path, "justification":args.justification,
        }))
        .expect("process review fields serialize");
        Ok((tool, legacy))
    }
}

/// Classify literal arguments as words. For an explicit shell command string,
/// use the same static effect classifier as the retired Bash entry point.
pub(super) fn classify_argv(argv: &[String]) -> Option<(shell::Effect, Vec<String>)> {
    let (program, args) = argv.split_first()?;
    let basename = program.rsplit('/').next()?;
    if matches!(basename, "bash" | "sh" | "zsh" | "dash" | "ksh") {
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            if matches!(
                arg.as_str(),
                "-o" | "+o" | "-O" | "+O" | "--rcfile" | "--init-file"
            ) {
                args.next();
                continue;
            }
            if let Some(flags) = arg.strip_prefix('-')
                && !flags.starts_with('-')
                && flags.chars().all(|flag| flag.is_ascii_alphabetic())
                && flags.contains('c')
            {
                let parsed = shell::parse(args.next()?);
                return shell::classify(&parsed).map(|(effect, words)| (effect, words.to_vec()));
            }
            if !arg.starts_with('-') || arg == "--" || arg == "-" {
                break;
            }
        }
    }
    shell::effect(argv).map(|effect| (effect, argv.to_vec()))
}

fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

#[async_trait::async_trait]
impl Tool for ProcessTool {
    fn retry_safety(&self) -> otto_core::model::RetrySafety {
        PROCESS_RETRY.1
    }

    fn definition(&self) -> ToolDefinition {
        let mut schema = process_definition();
        if let Some(note) = write_scope_note(&self.0.write_scope) {
            schema.description = format!("{} {note}", schema.description);
        }
        schema
    }

    fn with_write_scope(&self, scope: &WriteScope) -> Option<Box<dyn Tool + Send + Sync>> {
        Some(Box::new(Self(BashTool {
            write_scope: scope.clone(),
            ..self.0.clone()
        })))
    }

    async fn approval_spec_async(
        &self,
        input: &RawValue,
        cancel: &CancellationToken,
    ) -> Result<Option<super::super::ApprovalSpec>, ToolResult> {
        let (tool, review) = self.prepare(input)?;
        let Some(mut spec) = tool.approval_spec_async(&review, cancel).await? else {
            return Ok(None);
        };
        let mut details: serde_json::Value = serde_json::from_str(&spec.details)
            .map_err(|_| tool.argument_error("invalid process approval details"))?;
        details["argv"] = json!(tool.process_argv);
        details["timeout_seconds"] = json!(tool.timeout.as_secs());
        spec.details = details.to_string();
        // Read grants need the original path/config revision when applied.
        let mut version = if spec.persistent {
            let original = tool
                .approval_spec(&review)?
                .ok_or_else(|| tool.argument_error("process read grant is unavailable"))?;
            serde_json::from_str(&original.version)
                .map_err(|_| tool.argument_error("invalid process approval revision"))?
        } else {
            json!({})
        };
        version["input"] = json!(crate::approval::digest(input.get()));
        version["inner"] = json!(spec.version);
        spec.version = version.to_string();
        Ok(Some(spec))
    }

    async fn apply_approval(
        &self,
        input: &RawValue,
        cancel: &CancellationToken,
        request: &otto_core::approval::Request,
    ) -> Result<(), String> {
        let (tool, review) = self
            .prepare(input)
            .map_err(|_| "invalid process arguments")?;
        tool.apply_approval(&review, cancel, request).await
    }

    async fn execute(&self, input: &RawValue, cancel: &CancellationToken) -> ToolResult {
        match self.prepare(input) {
            Ok((tool, review)) => match tool.approval_spec(&review) {
                Ok(None) => tool.execute(&review, cancel).await,
                Ok(Some(_)) => tool.argument_error("approval required; the process did not run"),
                Err(result) => result,
            },
            Err(result) => result,
        }
    }

    async fn execute_approved(
        &self,
        call: ToolCall<'_>,
        cancel: &CancellationToken,
        request: &otto_core::approval::Request,
    ) -> ToolResult {
        match self.prepare(call.arguments) {
            Ok((tool, review)) => {
                let digest = crate::approval::digest(call.arguments.get());
                let matches_input =
                    serde_json::from_str::<serde_json::Value>(&request.subject.version)
                        .ok()
                        .is_some_and(|revision| {
                            revision["input"].as_str() == Some(digest.as_str())
                        });
                if matches_input
                    && matches!(request.subject.source.as_str(), "run_process" | "sandbox")
                {
                    tool.execute_inner(&review, cancel, true).await
                } else {
                    tool.argument_error("invalid process approval")
                }
            }
            Err(result) => result,
        }
    }
}
