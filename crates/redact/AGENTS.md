# The otto-redact crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: detecting and removing secrets and personal data from text at process
  and provider boundaries: the `Redactor`, text canonicalization (`safetext`),
  the tool-argument placeholder contract (`tool_arguments`) and URL userinfo
  extraction (`urlprivacy`, `gourl`).
- Dependencies: `otto-core` and external crates. This crate never imports
  `otto-sandbox`, `otto-session`, `otto-application` or a crate above them.
  `otto-core` never imports this crate: a core port that needs redaction takes
  a trait defined in core (`RecallRedaction`) that `Redactor` implements here.
- Redaction results, marker text, `ARGUMENT_POLICY` and `ARGUMENT_ERROR` are
  security contracts and appear in the tool definitions sent to the model. A
  change updates the tests and the canonical docs in the same change; see
  [credential detection](../../docs/development/credential-detection.md).
- Test fixtures contain secret-shaped synthetic values. Keep them synthetic
  and see `.gitleaksignore` for the reviewed false positives.
- Callers import `otto_redact::<module>`. Neither this crate nor its callers
  re-export them.
- Unit tests sit next to the code. Run them with `cargo test -p otto-redact`.
