# `otto-redact`

`otto-redact` detects and removes secrets and personal data from text at process and provider boundaries. It holds no provider, session, tool-execution or sandbox logic.

## Scope and entry points

- [`src/redactor.rs`](src/redactor.rs) and `src/redactor/`: `Redactor` (exact-value replacement, credential-pattern detection, PII detection, the egress guard on provider requests, recording copies), `StreamRedactor`, `REDACTION_MARKER` and `encode_json_string`. `Redactor` implements `otto_core::redaction::RecallRedaction`.
- [`src/safetext.rs`](src/safetext.rs): deterministic text canonicalization, secret value forms, `SecretCollector` and the redaction marker selection shared by the redactor and the URL checks.
- [`src/tool_arguments.rs`](src/tool_arguments.rs): the reserved-placeholder contract for operational tool arguments (`argument_error`, `guards_arguments`, `contains_placeholder`, `placeholder_only`, `ARGUMENT_POLICY`, `ARGUMENT_ERROR`).
- [`src/urlprivacy.rs`](src/urlprivacy.rs): URL userinfo extraction (`userinfo_forms`, `has_userinfo_password`, `endpoint_host`, `url_secret_forms`). Its private parser is `src/gourl.rs`, a port of Go's `net/url` checked against vectors produced by Go.

## Boundaries

- Dependencies: `otto-core` (messages, provider requests, `AgentError`, `RecallRedaction`) and external crates (`regex`, `memchr`, `url`, `base64`, `sha2`, `chrono`, `serde_json`). It never imports `otto-sandbox`, `otto-session` or a crate above them.
- `otto-core` does not import this crate. The `Session` port takes `&dyn RecallRedaction`.
- Dependents: `otto-agent`, `otto-auth`, `otto-compaction`, `otto-log`, `otto-provider`, `otto-sandbox`, `otto-session`, `otto-tool`, `otto-shell-tool`, `otto-session-tools`, `otto-mcp`, `otto-memory`, `otto-plugin`, `otto-subagent`, `otto-assembly`, `otto-controller`, `otto-cli` and, in tests, `otto-tui`.

## Trace a change

For a credential pattern that is not detected, start at `redactor/credential_patterns.rs`. For a value that stays in a provider request, start at `Redactor::guard_provider_request`. For an environment variable whose URL form is not classified, start at `urlprivacy.rs`. For a placeholder that reaches a tool, start at `tool_arguments.rs`. Detector rules and limits are in [credential detection](../../docs/development/credential-detection.md).

## Verification

Run `cargo test -p otto-redact`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
