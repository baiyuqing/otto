# Shell sandbox and endpoint trust

[User manual](../user-manual.md)

### Interactive sandbox setup

Run `otto sandbox setup` to choose network access and optionally add the built-in
GitHub CLI recipe. Use `--config PATH` for another configuration file and `--cwd
PATH` to select the workspace used by the check. No model or provider login is
required.

The wizard previews the proposed settings, not a change to the running sandbox.
Ordinary Seatbelt Bash can read host files except denied paths. The preview
lists read exceptions, additional denied paths, commands configured to run
outside Seatbelt, allowed environment names and the network setting. It enables Seatbelt,
preserves existing extra permissions and unrelated TOML content, and changes only
the sandbox table. Cancel or end input to leave the file unchanged. Configuration
uses a separate `[sandbox]` table; unsupported layouts are rejected without edits.
Changes apply to future processes using that config file, not just the selected
workspace.

The GitHub CLI recipe adds its configuration directory to `read_paths`, which is
an exception to the built-in read denylist entry `~/.config/gh`. The wizard uses
an existing absolute `GH_CONFIG_DIR`, or defaults to `~/.config/gh`. The recipe
does not add `GH_CONFIG_DIR` to `allow_env` and prints no launch command,
because `gh` finds `~/.config/gh` through the real `HOME`. The exception can
expose saved GitHub credentials to shell commands. Run `gh auth login` outside
Otto first if the configuration directory is missing.

Choose `check` to test sandbox startup and, when selected, GitHub CLI availability
(`gh --version`) and whether the configuration directory is readable. The check
does not contact GitHub or verify authentication or network connectivity.
Choose `save` to write the reviewed configuration.

### `bash` sandbox policy

The `bash` tool runs `command` with the configured shell as `<shell> -c
<command>`, for example
`{"command":"make check","timeout_seconds":600}`. `timeout_seconds` (1 to 3600)
overrides `[agent].shell_timeout` for that call. Ordinary commands, including
pipelines and scripts, run with the configured sandbox and do not require
per-call approval. Classified effects (such as `git push` or recursive
deletion), escalation and persistent read grants use the approval policies
below. `[sandbox] excluded_commands` patterns apply to the command string. The
explicit `off` setting remains unconfined.

On macOS, the default is `--sandbox auto`, which means Seatbelt. The sandboxed
command can write the whole workspace, the admitted linked worktrees and the
Otto-managed private `tmp` and `cache` directories beneath your user cache. It
can read every path on the host except the paths on the
[read denylist](#a-sandboxed-command-reads-every-path-except-the-read-denylist).
`HOME` is your real home directory, so `~` in a command names your home
directory. The private per-session `home` directory does not exist. A write
under `~` outside the writable set fails with a write denial, and `TMPDIR` is
the writable scratch location.
Otto keeps generated sandbox profile files in a separate private `profiles` directory
that the sandboxed child cannot read. Source, tests and generated files remain
writable. Git program settings/hooks and workspace identity are protected;
see [Git metadata restrictions](#git-metadata-is-read-only-in-the-seatbelt-sandbox).

A sub-agent whose `AGENT.md` declares `write_policy: read_only`,
`propose_only` or `owned_paths` runs Bash under a separate profile with a
smaller writable set: the private `tmp` and `cache` directories and, for
`owned_paths`, the paths of the selected workspace that match its
`write_paths` patterns. Its read rules and Git metadata restrictions are the
same as the session's. Otto writes that profile to the `profiles` directory on
the agent's first Bash call and runs the startup self-test under it before the
command starts. Without Seatbelt such a Bash call does not run; see
[write policies](automation.md#write-policies-limit-edit-write-and-bash).

When the selected workspace is a Git worktree, Otto also admits the other
worktrees of that repository. Candidates come from `git worktree list
--porcelain` run in the workspace. A candidate is admitted only when its own
`.git` entry links back to the workspace's common Git directory: a regular
`.git` file whose `gitdir:` target is a directory directly below
`<common>/worktrees`, or a `.git` directory that is `<common>` itself. The
listing alone is not sufficient, because it is derived from
`.git/worktrees/<id>/gitdir` files that a sandboxed command can write.
Records marked `bare` or `prunable`, `.git` entries that are symbolic links,
and paths that fail to canonicalize are not admitted. Bash can read and write
admitted worktrees without a `read_paths` entry; their `.git`
metadata and Otto workspace identity stay read-only. This does not admit a
similarly named directory, a different repository, or change the file tools'
selected-workspace boundary. Otto rediscovers this set at startup and
`/sandbox reload`.

`network = "allow"` is the default and permits ordinary IP networking and local
IP binds. `network = "deny"` blocks IP networking and local binds.
Unix sockets stay blocked in both modes, except for the
exact `/private/var/run/mDNSResponder` path, which `network = "allow"` permits
because `getaddrinfo` connects it directly to resolve hostnames. Docker/Podman
sockets, SSH agents, and similar host control sockets remain unavailable.
`network = "allow"` also permits lookups of the `com.apple.trustd` and
`com.apple.trustd.agent` services, which the Security framework uses to verify
TLS server certificates; without them a client that verifies certificates
through that framework fails with an opaque trust error such as
`x509: OSStatus -26276`.

**Filtered networking (macOS).** Set the mode and the policy together in the
configuration file. Restart Otto when entering or leaving this mode. Use
`/sandbox reload` to change the rules while staying in filtered mode.

```toml
[sandbox]
network = "filtered"

[sandbox.network_policy]
allowed_domains = ["crates.io", "*.crates.io"]
allowed_destinations = []    # exact host:port, including saved approvals
denied_domains = ["blocked.crates.io"]
unknown_domain = "ask"       # default "deny"
allow_local_binding = false
allowed_local_ports = []      # direct loopback TCP connections
allowed_unix_sockets = []     # exact absolute socket paths
```

Each command and its descendants share a temporary authenticated loopback
proxy. Seatbelt denies direct IP connections except that proxy and explicit
local exceptions. Otto replaces `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and
their lowercase variants and removes `NO_PROXY`. Use clients that support
HTTP CONNECT (typically HTTPS) or SOCKS5 with remote DNS and authentication.
Plain HTTP forward requests and clients that require direct DNS or UDP are
not supported. The proxy closes on command completion. A proxy failure does
not switch the command to unrestricted networking.

Lists default to empty. A hostname matches exactly, case-insensitively;
`*.example.org` covers subdomains but not the apex. A deny takes precedence.
Domain rules cover all TCP ports. `allowed_destinations` grants only the listed port. The proxy checks the destination
before DNS. Direct connections require validated public addresses. IP literals and
mixed public/private DNS answers are refused. This is not URL or content
filtering: an allowed service may itself forward data. Local exceptions skip
domain checks. Granting a local proxy or control socket can effectively grant
much broader access. `allow_local_binding` is independent of outbound access.

When an **already permitted** hostname returns only synthetic `198.18.0.0/15`
answers, HTTP CONNECT and SOCKS5 can use the same [administrator-enrolled
verification resolver](safety-and-tools.md#optional-dns-verification-for-tun-networks)
as the web tools. The proxy never connects to the synthetic addresses. It
checks every replacement address against its own public-only policy and keeps
the authorized port. Without a matching enrollment or real public DNS answers,
the connection fails. A new destination grant does not fix a DNS failure.
This does not enable `web_fetch` or `web_search` in `filtered` mode.

**Optional trusted SOCKS relay (filtered shell only).** Instead of enrolling
another DNS service, an administrator can install `filtered-relay.json` beside
`web-resolvers.json` with the same ownership and permission requirements.
Example (use the actual TUN source and local SOCKS5 or mixed port):

```json
{"source":"198.18.0.1","socks_port":1080,"hosts":["www.example.org"]}
```

Only already permitted TCP 443 requests with exclusively synthetic answers
(up to 32), a matching local route source and an exact listed hostname
(up to 32 lowercase names, no wildcards) qualify. This takes precedence over
resolver enrollment. Otto sends the hostname to `127.0.0.1` via SOCKS5,
rechecks enrollment and source after negotiation and does not retry another
route on relay failure. Removing the file disables delegation for new requests.
No child socket exception or access to the proxy controller is required.

**Trust boundary:** the listener is unauthenticated. The source does not prove
VPN identity. Only enable this on a host where the listener is trusted and
protected from replacement. The relay controls final DNS, address filtering
and routing (including any traffic sniffing); Otto cannot enforce public-only
IPs or verify the final destination on this path. Port 443 does not require
TLS; clients should verify certificates. Leave disabled if this is unacceptable.

For an HTTP CONNECT 502, check `sandbox_proxy_failure` in the failed Bash
command's exit summary (also a warning on hosts with process logging).
The codes distinguish `dns_resolution_failed`,
`non_public_address`, `unverified_tunnel`, `upstream_connect_failed` and
`upstream_timeout`. These codes do not include hostnames or addresses. A
policy refusal is separate (HTTP 403) and occurs before DNS.

For a `network-proxy` denial in `ask` mode, Bash can submit a new call with
`sandbox_network_destination` (one lowercase `host:port`) and a justification.
The local TUI offers these choices for the main session's Bash tool:

- **Approve once** (default): grant this command and its children access.
- **Session**: also allow the exact host and port for later Bash commands in
  this open session. Rebuilding the runner keeps it. Closing or reopening the
  session clears it. It is not inherited by separate subagent sessions.
- **Always**: also save the exact destination under `[sandbox.network_policy]`
  in the active configuration. It applies to sessions using that sandbox and
  future processes reading that configuration. The edit needs an explicit
  table header, checks for concurrent changes and rolls back on reload failure.
- **Deny**: do not run the command or grant access.

Only an explicit choice extends access. Other frontends keep the one-command
approval flow. AUTO requires consent. No failed command is replayed automatically.
A saved network grant does not authorize future command effects. No choice
can override a domain deny or combine with exclusion, escalation or a persistent
read request. To list or revoke grants, see [sandbox commands](slash-commands.md).
Filtered mode does not proxy Otto's
own provider traffic; native web tools are disabled rather than given direct
network access.

The command environment is rebuilt from one captured process snapshot. Otto
never restores provider API-key variables, `OTTO_API_KEY`, loader-injection
variables, shell-startup injection variables, `SSH_AUTH_SOCK`, or Otto's own
sandbox variables. `allow_env` restores only exact names after filtering and is
high risk because it grants the restored value to untrusted command code.
Restored values are still added to Otto's exact-value redactor.

Otto also withholds variables that are likely to carry a secret. You can
restore one with `[sandbox] allow_env`, by exact name. A variable is withheld
when its name:

- ends in `_TOKEN`, `_SECRET`, `PASSWORD`, `PASSWD`, `PWD`, `_KEY`, `_DSN`,
  `_CREDENTIAL` or `_CREDENTIALS`, which covers `PGPASSWORD`, `MYSQL_PWD`,
  `STRIPE_KEY`, `GPG_KEY` and `SENTRY_DSN`. `PWD` and `OLDPWD` (the working
  directory) and names ending in `_PUBLIC_KEY` are not withheld. `SSH_KEYCHAIN`
  does not end in `_KEY` and is not withheld.
- is one of the fixed names for cloud and CI credentials, such as
  `AWS_ACCESS_KEY_ID` or `GOOGLE_APPLICATION_CREDENTIALS`.

A variable is also withheld when its value is a URL with a non-empty password,
such as `DATABASE_URL=postgres://user:secret@db.example/app`. A URL with only a
username (`ssh://git@host`) is passed. Proxy variables (`HTTPS_PROXY` and the
like) are passed even with a password, so an authenticating proxy keeps
working. Their credentials are redacted from output.

If Otto would need to retain more than 512 sensitive values or more than 1 MiB
of sensitive-value bytes for exact redaction, it fails closed by disabling
`bash` for that process. Exact-value redaction is defense in depth only: if a
command transforms or encodes a secret, Otto may not be able to redact it.

If you explicitly select `--sandbox off`, Otto prints a persistent local warning
and `bash` runs unsandboxed as your current user. In that mode,
`network = "deny"`, cache replacement, `deny_read_paths` and `read_paths` no longer
constrain the shell.

Use `/sandbox` to check ordinary Bash's boundary before deciding. Approval for
an effect such as a push or a deletion authorizes that command once and does
not change confinement. An excluded command already runs outside Seatbelt;
its effect approval does not add a new exclusion. A one-command escalation is
also distinct from a read grant saved in `read_paths` for later commands and
sessions.

Under Seatbelt, the model may set `sandbox_permissions` to
`require_escalated` with a justification. Otto prepares the exact command and
routes it through the session's approval policy before dispatch. AUTO may
authorize the exact operation after isolated review; MANUAL and human-required
requests wait for your decision. Approve those through the TUI, Web,
chat card, or `/approve <request-id> [feedback]` in the REPL; use
`/deny <request-id> [feedback]` or `/withdraw <request-id>` to decline or withdraw.
The approved command runs once through the unconfined driver with the same
filtered environment. It does not require the model to issue the command again.
Subagent requests use the same service and are scoped to their task. A proposal
confirmation cannot grant elevation. Execution requests expire after ten
minutes; cancellation withdraws pending foreground requests. Persistent
read-path requests explicitly disclose that they change sandbox configuration.

Commands matching `[sandbox].excluded_commands` run through the same unconfined
driver without an escalation approval. An excluded command in one of the
[classified commands](#classified-commands-wait-for-approval-inside-the-sandbox)
classes still waits for that approval and then runs unconfined. Exclusions
apply to child agents and `otto --prompt` runs as well, and only to simple
commands; see [`[sandbox]`](getting-started.md#configuration) for the entry
syntax and the rule.

### A sandboxed command reads every path except the read denylist

Seatbelt allows reads of all paths and then denies the paths below. Every path
that is not on this list is readable, including files in your home directory
that are not named here. A denylist protects listed locations only: a
credential stored at an unlisted path is readable and, with
`network = "allow"`, can be sent off the host.

The built-in entries are relative to your home directory. Each entry denies the
path and everything below it, whether or not the path exists:

- Credentials of tools and services: `.ssh`, `.gnupg`, `.aws`, `.azure`,
  `.config/gcloud`, `.kube`, `.docker`, `.netrc`, `.git-credentials`, `.npmrc`,
  `.pypirc`, `.cargo/credentials.toml`, `.cargo/credentials`,
  `.gem/credentials`, `.m2/settings.xml`, `.terraform.d/credentials.tfrc.json`,
  `.config/gh`, `.config/helm`, `.config/op`, `.oci`, `.pgpass`, `.my.cnf`,
  `.vault-token`, `.yarnrc.yml`, `.gradle/gradle.properties`,
  `.composer/auth.json`.
- Credentials of coding agents, Otto's own included, and Otto's session
  transcripts: `.otto/auth`, `.otto/sessions`, `.claude/.credentials.json`,
  `.codex/auth.json`. Otto stores sessions only under `~/.otto/sessions`.
  `~/.otto/config.toml` stays readable.
- Shell and REPL history: `.zsh_history`, `.bash_history`, `.zsh_sessions`,
  `.local/share/fish/fish_history`, `.python_history`, `.node_repl_history`,
  `.psql_history`, `.mysql_history`.
- Personal data kept by macOS and browsers: `Library/Keychains`,
  `Library/Cookies`, `Library/Safari`,
  `Library/Application Support/Google/Chrome`,
  `Library/Application Support/Firefox`,
  `Library/Application Support/BraveSoftware`,
  `Library/Application Support/Microsoft Edge`,
  `Library/Application Support/Arc`, `Library/Messages`, `Library/Mail`.
- Every private sandbox state root `~/Library/Caches/otto-sandbox-*`, except the
  `tmp` and `cache` directories of the running session.

Three configuration and runtime inputs change the effective list:

- `[sandbox] deny_read_paths` adds entries. Each entry is an absolute path or
  starts with `~/`, like `read_paths`, and need not exist. It takes effect on
  `/sandbox reload`. An entry that equals or contains the workspace or a linked
  worktree is rejected and the sandbox does not start. An entry below the
  workspace is accepted: reads of that subtree are denied and writes stay
  allowed.
- A built-in entry that equals or contains the workspace or a linked worktree
  is skipped, because the sandbox cannot work without reading it. In the REPL,
  `/sandbox` prints `Sandbox deny_read_paths <path>: contains a writable root; not applied`
  for each skipped entry. The TUI prints `Read denial "<path>": contains a writable root; not applied.`
- `[sandbox] read_paths` lists exceptions inside the denylist. An entry is
  active only when its resolved path equals or lies below a denied path. An
  entry that is not below any denied path, or that is an ancestor of a denied
  path, is inert: it changes nothing. In the REPL, `/sandbox` prints
  `Sandbox read_paths <path>: not below any denied path; remove it from read_paths`.
  The TUI prints `Read exception "<path>": already readable; no effect.`
  For example, `~/.otto` does not lift the denial of `~/.otto/auth`. Otto
  rejects `read_paths` that overlap Otto's private sandbox state. An
  unavailable configured `read_paths` entry is skipped until it exists again;
  remove obsolete entries from the configuration to keep the policy clear.

Add only the narrow exceptions you need. An exception for a credential
location lets command code read it and, with `network = "allow"`, send it off
the host.

The `bash` tool's `sandbox_read_path` argument and `/sandbox allow <path>`
accept only a path that the denylist covers. For any other path the tool
returns `path is already readable; run the command without sandbox_read_path`
and the REPL reports `path is already readable; no read_paths entry is needed`.

Writes are unchanged. Limitations of this policy:

- Commands that match `excluded_commands` run unconfined and read every path,
  including `deny_read_paths` entries.
- `HOME` is the real home directory, but the cache variables
  `XDG_CACHE_HOME`, `GOCACHE`, `GOMODCACHE`, `NPM_CONFIG_CACHE`, `PIP_CACHE_DIR`,
  `UV_CACHE_DIR` and `CARGO_HOME` point into the private `cache` directory.
  The cargo, go, npm, pip and uv caches therefore download dependencies again in
  every session, and cargo does not read `~/.cargo/config.toml` (registry
  mirrors, build settings) or `~/.cargo/credentials.toml`. `RUSTUP_HOME` is not
  set, so the rustup proxy finds `~/.rustup` through `HOME`.
- `ZDOTDIR` points to the private `tmp` directory, so `zsh -c` does not source
  `~/.zshenv`, `~/.zprofile` or `~/.zshrc`. `BASH_ENV` and `ENV` stay withheld.

### Classified commands wait for approval inside the sandbox

Under Seatbelt, Otto parses each `use_default` command and each command
matching `[sandbox].excluded_commands`, and classifies it before it runs. A
command in one of two classes creates an approval request; after approval it
runs inside the sandbox, without escalation, or through the unconfined driver
when it is an excluded command. The model does not need to give a
justification.

| Class | Commands | Authority |
| --- | --- | --- |
| Changes external state | `git push` (not `--dry-run`); `gh` except read-only subcommands such as `pr view`, `issue list`, `run watch`, `search` and `api` with `GET`; `curl` with data, form, upload or a method other than `GET`/`HEAD`; `wget` with post/body data or such a method; `npm`/`pnpm`/`yarn` `publish`, `unpublish`, `deprecate`; `cargo publish`, `yank`, `owner`; `docker`/`podman push`; `twine upload`; `gem push`; `kubectl` apply, create, delete, patch and other mutating verbs; `helm` install, upgrade, uninstall, rollback, push; `terraform`/`tofu` apply, destroy, import | `Boundary` |
| Deletes workspace or repository content | `git reset --hard`; `git clean -f` (not `-n`); `git checkout -f`, `--` or `.`; `git restore` without `--staged` only; `git switch -f`/`--discard-changes`; `git stash drop`/`clear`; `git branch -D`; `git reflog expire`/`delete`; `git filter-branch`/`filter-repo`; `rm -r`; `find -delete` | `Bounded` |

Looking up a program with `command -v gh` does not run `gh` or require
external-write approval. A lookup next to a real write does not exempt the
write: in `command -v gh && gh pr create`, the PR creation requires review.

Every simple command in a list or pipeline is checked, including commands in
substitutions, commands after `env`, `sudo`, `timeout`, `xargs` and similar
wrappers, and commands run by `find -exec`. Arguments written as `$VAR` or
other expansions are not known; flags written literally after them still
count, so `find "$DIR" -delete` is classified.

| Approval mode | Changes external state | Deletes workspace or repository content |
| --- | --- | --- |
| allow rule matches | runs | runs |
| AUTO | isolated review | runs, recorded as bounded authority |
| MANUAL | you decide | you decide |
| `never` policy | rejected | runs, recorded as bounded authority |
| YOLO | runs | runs |

An `allow` command-prefix rule such as `["git", "push"]` approves matching
requests in every mode. A `git push` review requires branch, remote and
outgoing-diff facts; without them the request goes to you.

Limits of this check:

- It reads the command text. Programs started by a script, `make`,
  `npm run`, `python -c`, `bash -c` or `eval` are not classified. Only
  `[sandbox] network = "deny"` stops network writes from them.
- Cloud CLIs such as `aws`, `gcloud` and `az` are not classified.
- A `require_escalated` request that is not an excluded command keeps its
  own approval.
- `/approve <id> always` adds the command to `excluded_commands`; a
  classified command added this way still asks on each run.
- With `--sandbox off`, on Linux and in `otto --prompt` runs, which have no
  approval flow, commands are not classified.

### Git metadata is read-only in the Seatbelt sandbox

Git runs hooks and the programs named in its configuration outside the
sandbox, so a sandboxed command must not write them. Under Seatbelt, these
paths are read-only in the workspace and in every admitted worktree, whether
or not they exist, and no setting turns this off:

- `<workspace>/.git` (the entry itself, so it cannot be renamed or removed)
- `<workspace>/.git/config`
- `<workspace>/.git/config.worktree`
- `<workspace>/.git/commondir`
- `<workspace>/.git/hooks` and everything below it
- below `<workspace>/.git/modules` (submodule Git directories), at any depth:
  files named `config`, `config.worktree` and `commondir`, and every `hooks`
  directory with its contents
- below `<workspace>/.git/worktrees`, at any depth: files named
  `config.worktree`

`.git/worktrees/<id>/gitdir` and `.git/worktrees/<id>/commondir` stay
writable because `git worktree add` creates them. The worktree admission
described above does not trust them. A sandboxed command can still point a
linked worktree's `commondir` at another directory, and the user's next git
command in that worktree reads its configuration from there. Nested
repositories (`<dir>/.git` below the workspace) are not covered, so `git
clone` and `git init` into a subdirectory work in the sandbox.

The `write` and `edit` tools run outside the sandbox and refuse the paths
above, with or without `--sandbox off`. They refuse more than the sandbox
does, because they never need these paths: at any depth in the workspace, a
`.git` entry, and below any `.git` component the files `config`,
`config.worktree`, `commondir` and `gitdir` and every `hooks` directory. The
comparison ignores letter case the way APFS does (including U+212A KELVIN
SIGN for `k` and U+017F LATIN SMALL LETTER LONG S for `s`) and applies after
symbolic links are resolved, both before the write starts and again at the
final rename.

Commands that fail in the sandbox because they write these paths: `git init`
in the workspace, `git config` without `--global`, `git remote add` and
`set-url`, `git push -u`, `git branch --set-upstream-to`, creating a branch
that tracks a remote branch, `git submodule init`, `git submodule update`
when it clones a submodule into `.git/modules`, and hook installers such as
`pre-commit install`.

Commands that are not affected: `git commit`, `checkout`, `branch` without
tracking, `fetch`, `pull`, `merge`, `rebase`, `stash`, `worktree add`,
`clone` into a subdirectory.

To run one of the failing commands, the model sets `sandbox_permissions` to
`require_escalated`, and you enter `/approve <id>`.

### A failed command lists what the sandbox denied

When a `bash` command exits non-zero or is killed by a signal, its result can
include a `sandbox_denied:` section between the stderr block and the
`exit_code:` line. Each line is one refused operation and its target, for
example `file-read-data /Users/me/.ssh/config` or
`file-write-create /path/to/workspace/.git/hooks/pre-commit`. The system
prompt instructs the model to answer a denied read outside the workspace by
requesting a persistent read grant with Bash's `sandbox_read_path` argument, and a denied write to `.git` metadata or
outside the workspace by requesting `require_escalated`.

After the list, the section has the line:

`note: denials can include harmless probes; compare exit status and stderr with the denied target before requesting more access.`

A tool can probe a path, fall back and still succeed or fail for another
reason, so compare the exit status and stderr with the listed target before
requesting more access.

When a listed denial has a `file-read` operation, the section ends with the line:

`hint: if a denied read on the sandbox read denylist blocked the task, request a persistent exception with sandbox_read_path; do not escalate for an incidental probe`

Limits:

- Only commands with a non-zero exit code or a signal get the section. A
  command that exits 0 is not delayed and has none.
- Otto waits 300 ms after the exit for the macOS log to deliver events, so a
  denial that arrives later is missed.
- At most 20 distinct (operation, target) pairs are listed, followed by
  `[N more omitted]` when there are more. The driver keeps the latest 256
  events; older ones are dropped.
- An opaque per-command tag separates concurrent commands. Logs are diagnostic,
  never evidence of consent. Late or missing events can make the list incomplete.
- Seatbelt events need `/usr/bin/log`, which is unavailable when Otto itself
  runs inside a sandbox. Proxy policy refusals are reported independently.
- Commands that run outside the sandbox (`--sandbox off`, excluded or approved
  commands) have no section.

### Seatbelt limitations

Otto depends on Apple's deprecated `/usr/bin/sandbox-exec`. It improves
command isolation on macOS, but it is not a VM boundary. Otto does not claim
protection against same-user or same-kernel attacks, pre-existing hard links,
`setsid` escaping Otto's process-group cleanup, resource exhaustion, or
intentional damage inside the writable workspace. Docker and Apple Container are
not detected or supported.

#### Bash output

The default shell timeout and the general tool-output cap are listed in
[Limits and deadlines](limits.md#shell-calls-and-tool-output). The `read` and
`web_fetch` tools additionally bound body text to 4 KiB. A `bash` result contains the stdout and stderr text after
UTF-8 normalization and secret redaction, then any sandbox denials and the exit
code, signal, timeout or cancellation. Each stream returns at most 4 KiB, or
the configured output cap when it is smaller. A longer stream keeps the first
and last half of that limit and reports how many bytes were omitted. Omitted
bytes are not written anywhere. Filter locally and print only the needed
lines, or redirect a long run to a file and search that file.

The model, the session transcript and the live terminal receive the same
result text, so later turns and a resumed conversation still include it.

When several small lookups contribute to one answer, combine them in a shell
pipeline or a short script and return the result with enough evidence to check it.
A single targeted lookup is sufficient when it answers the question. If the
requested text is missing after one fallback, report what the exit status or
other evidence establishes instead of repeating equivalent commands.

For tests, use a quiet reporter or a local script to select failures and their
diagnostics. The script must preserve the runner's exit status, account for
pipeline failures, and verify the run completed. No matches for `error` does
not establish success. For data tasks, use Bash or Python to filter or aggregate
locally and print only the requested result. Saved logs are untrusted data.
Configure the shell timeout and output caps with `--shell-timeout` and
`--max-output-bytes` or `[agent]`.

## Provider endpoint trust

Origin grants, the built-in trusted origins and the plaintext HTTP
acknowledgement are described in [endpoint trust](getting-started.md#endpoint-trust).
Grants are checked before credential lookup or network access, and provider
redirects are disabled. A grant authorizes the entire origin, including every
path. Project configuration, model changes and URL overrides cannot grant trust.

Provider transports check every DNS answer before connecting. A result set with
any metadata/link-local address is rejected in full, including mapped IPv4 and
well-known NAT64 forms; DNS cannot silently fall back to another resolver.
Private/local addresses remain usable only behind the independent origin grant.
Owned provider completion and catalog clients disable environment/system proxies
(including `HTTP_PROXY`, `HTTPS_PROXY`, and `ALL_PROXY`) because a proxy could
resolve the destination outside this policy. Transparent OS/network routing is
outside Otto's resolver boundary; grants are still not service certification.

---

Previous: [Safety and tools](safety-and-tools.md) · [Documentation index](../README.md) · Next: [Limits and deadlines](limits.md)
