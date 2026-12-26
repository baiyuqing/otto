# Outbound network security: preventing server-side request forgery (SSRF)

Status: design approved (option B, 2026-12-26). The implementation uses
administrator-enrolled DNS JSON endpoints for independent resolution; even
a trusted tunnel never authorizes dialing synthetic addresses. See the
[operator instructions](../manual/safety-and-tools.md) and the
[release gate](../development/workflow.md). Offline simulations do not
establish compatibility with any specific live VPN deployment.

## Decision and scope

Authorize the operation and its destination together. A model may supply data
for an operation, but cannot choose the authority used to send it. For example,
a configured local model can receive inference requests without becoming a
valid target for a general web fetch.

Treat chat, workspace files, generated tool arguments, retrieved content and
remote responses as untrusted. Apply policy on the machine opening the
connection, including when an attached client submits a turn. Neither the UI
nor an approval for a different operation supplies network authority.

This protects requests Otto initiates. It cannot govern subsequent requests
made by an independent service, enforce isolation for unsandboxed processes,
or establish that a public service is safe to receive sensitive content.
Keep secret checks, approvals and OS isolation as separate requirements.

## Baseline and ownership

The [web tools](../../crates/web-tools/README.md) own public destination checks.
The [tool manual](../manual/safety-and-tools.md) documents public-only access,
optional TUN re-resolution and refusal under both `deny` and `filtered`.
The [shell sandbox](../manual/shell-sandbox.md) has separate proxy and grant
semantics. Preserve those boundaries. Share decision rules and test cases,
not an HTTP client carrying credentials across trust domains. Follow the
[dependency map](../code-organization.md); no new crate is required by this spec.

## Authority model

| Request class | Who chooses the destination | Proposed enforcement |
| --- | --- | --- |
| Public web tools | Untrusted input | Only validated public HTTP(S); preserve tool-specific restrictions and approvals. |
| Configured service, including provider or HTTP MCP | Trusted operator configuration | Bind the service identity, origin, allowed operations and credential scope together. |
| Child process | Process under the active sandbox | Keep sandbox enforcement and its existing grant lifecycle; never import grants into web tools. |
| Undeclared network operation | Nobody | Refuse before dispatch. |

The host assigns a class at registration, never from a model-visible flag.
Configuration derived solely from a repository or remote message cannot confer
service authority. Resolve service references against trusted settings; require
explicit operator confirmation for ambiguous provenance. A service adapter
constructs the request from its configured base and permitted operations.
Reject any change to the authorized origin or operation scope. A configured
private service is not a general private network grant.

## Enforcement contract

1. Check the active mode, operation and caller permissions before resolution.
   An applicable denial wins over an approval. Do not extend shell-only modes
   to the control plane implicitly.
2. Parse once, normalize scheme, host and effective port, and reject ambiguous
   targets and embedded credentials. Preserve secret screening before network I/O.
3. For public requests, classify every IPv4 and IPv6 answer, including literal
   and mapped forms. Reject empty, mixed public/non-public or indeterminate
   results. Bind the connection to the approved addresses without a second
   independent lookup. Preserve hostname verification and TLS identity.
4. Disable automatic redirects. Where supported, resolve each hop against the
   previous URL, enforce the same policy, prohibit downgrade and cross-origin
   forwarding, and cap the chain. Do not broaden existing redirect restrictions.
5. Bind retries and connection reuse to the same authority and policy revision.
   Revalidate new connections. On reload, retire stale grants and connections
   before new dispatch. Never retry a denial through a less restricted client.
6. Scope credentials to the authorized service only. Public tools ignore ambient
   proxy settings. A configured service proxy must not confer web-tool access.

## Decision B: strict by default, explicit resolver trust

By default, refuse web requests when Otto cannot verify that the destination
is public. Explain the refusal and publish a migration notice for macOS TUN
users. Existing installations must not inherit trust automatically.

Only the operator may explicitly delegate final address verification to a
specified trusted resolver in a matching TUN environment. The resolver must
then enforce the public-only policy. Report the decision as delegated, not
independently verified. No model argument, workspace file, remote response or
ordinary tool approval can enable delegation.

This exception applies only to the documented TUN resolution case. All other
checks still apply, including explicit denials and restrictions on credentials
and redirects. Missing, mismatched or revoked trust means strict validation;
never silently fall back to unrestricted access.

### Switching networks without repeated configuration

Allow the operator to enroll multiple resolver and tunnel pairs once. Do not
require a profile selection, restart or settings edit on each switch. Use
strict verification whenever real public answers are available. For synthetic
answers, automatically select only a unique, currently verified enrollment.
Never infer trust from a product name, interface name or route alone.

On a network change, invalidate delegated decisions and pooled connections
before reuse. Recheck the active pair even when returning to a known network.
If verification fails, refuse only requests that require delegation and give
a concise recovery hint. Resume automatically once verification succeeds.

Acceptance: simulate direct access, Clash Verge/Mihomo, a second TUN provider,
an unknown tunnel, then direct access again in one process. Require no settings
writes or prompts after enrollment. Assert no stale connections or inherited
trust, including after revocation. These are targets, not compatibility claims.

Keep explicitly configured local providers and MCP services working within
their service scope. Preserve existing shell defaults. Invalid new settings
must not activate a permissive fallback; report which policy remains active.

## Audit and recovery

Return a stable reason and a safe next action. Log only operation class,
policy revision, decision, reason code and an opaque correlation ID. Omit
URLs, hostnames, query strings, resolved addresses, headers, bodies and raw
transport errors. Do not store diagnostics in session history. A missing log
sink cannot change a refusal. Recovery requires correcting trusted settings
or connectivity and submitting a new request, not relaxing policy on retry.

## Rollout and offline acceptance

- **P0 — public requests.** Web-tool owners use a fake resolver and recording
  transport. For both IP families, assert zero connections on invalid or mixed
  destinations and zero follow-up connections on disallowed redirects. Verify
  allowed requests connect only to approved peers, retain TLS identity and
  obey `allow`, `filtered` and `deny`. Verify default refusal for unverifiable
  TUN answers, delegated status only with matching explicit trust, and refusal
  after revocation or a network change. Verify that delegation cannot override
  `filtered` or `deny` or be enabled by model input.
- **P1 — service isolation and audit.** Provider, MCP and sandbox owners verify
  that a configured local service works while public web access to that same
  destination remains denied. Check that grants never cross classes, reload
  invalidates stale authority, and synthetic sensitive markers never appear
  in errors or audit records. Cover local and attached execution.
- **P2 — release checks.** Require each new network capability to name its
  authority source, enforcement owner, credential scope and offline tests.
  Include the shared cases in the local release checklist. Block rollout on
  any unexpected connection, credential disclosure or unclassified operation.

Use no live services or real credentials. Update canonical manuals and release
notes with implementation, not with this proposal. If a rollout must be paused,
disable the affected operation rather than substituting unrestricted networking.
