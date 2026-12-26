//! Rendering of the read, write, network and shell rule sections.

use super::*;
use crate::read_denylist::PRIVATE_ROOT_LEAF_PREFIX;
use crate::write_scope::PatternSegment;
use crate::{WritePattern, WriteScope};

/// The deny section (every `otto-sandbox-*` root, the denylist entries) and
/// the allow section after it (the session's own `tmp` and `cache`, the active
/// `read_paths` exceptions). Seatbelt applies the last matching rule, so the
/// allow section must follow the deny section.
pub(super) fn render_read_rules(
    policy: &ReadPolicy,
    directories: &PrivateDirectories,
    deny_message: &str,
) -> Result<String, Rejected> {
    let mut builder = String::new();
    builder.push_str("; OTTO-DYNAMIC-READ-DENY-BEGIN\n");
    let mut denied: Vec<Filter> = Vec::with_capacity(policy.deny_paths.len() + 1);
    denied.push(Filter::RegexPrefix {
        directory: policy.cache_base.clone(),
        leaf_prefix: PRIVATE_ROOT_LEAF_PREFIX,
    });
    denied.extend(
        policy
            .deny_paths
            .iter()
            .map(|path| Filter::Subpath(path.clone())),
    );
    write_rule(
        &mut builder,
        "deny",
        "file-read*",
        &denied,
        Some(deny_message),
    )?;
    builder.push_str("; OTTO-DYNAMIC-READ-DENY-END\n");
    builder.push_str("; OTTO-DYNAMIC-READ-ALLOW-BEGIN\n");
    let mut allowed: Vec<Filter> = vec![
        Filter::Subpath(directory_text(&directories.temp)?),
        Filter::Subpath(directory_text(&directories.cache)?),
    ];
    allowed.extend(policy.exceptions.iter().map(|root| {
        if root.kind == PathKind::Directory {
            Filter::Subpath(root.path.clone())
        } else {
            Filter::Literal(root.path.clone())
        }
    }));
    write_rule(&mut builder, "allow", "file-read*", &allowed, None)?;
    builder.push_str("; OTTO-DYNAMIC-READ-ALLOW-END");
    Ok(builder)
}

/// The allowed half of the write section for `scope`.
///
/// `writable` is the workspace roots and the private directories, the set
/// [`WriteScope::Workspace`] allows. The narrower scopes keep the private
/// directories and add only the workspace paths their patterns match, under
/// the selected workspace root: a pattern names a path relative to the
/// workspace the file tools write, never a sibling worktree.
pub(super) fn write_allow_filters(
    scope: &WriteScope,
    resolved: &ResolvedOptions,
    writable: &[String],
) -> Result<Vec<Filter>, Rejected> {
    let private = || -> Result<Vec<Filter>, Rejected> {
        Ok(vec![
            Filter::Subpath(directory_text(&resolved.directories.temp)?),
            Filter::Subpath(directory_text(&resolved.directories.cache)?),
        ])
    };
    match scope {
        WriteScope::Workspace => Ok(writable
            .iter()
            .map(|path| Filter::Subpath(path.clone()))
            .collect()),
        WriteScope::WorkspaceAnd(directory) => {
            let mut filters: Vec<Filter> = writable
                .iter()
                .map(|path| Filter::Subpath(path.clone()))
                .collect();
            filters.push(Filter::Subpath(directory_text(directory)?));
            Ok(filters)
        }
        WriteScope::PrivateOnly => private(),
        WriteScope::Paths(patterns) => {
            let mut filters = private()?;
            for pattern in patterns {
                filters.push(pattern_filter(&resolved.workspace, pattern)?);
            }
            Ok(filters)
        }
    }
}

/// The filter matching exactly the paths below `root` that `pattern` names.
///
/// A pattern of literal segments is a `literal`; literal segments followed by
/// one trailing `**` are a `subpath`, which also covers the directory itself
/// as `**` matching no segment does. Every other pattern is a regex anchored
/// at both ends: `root` and each literal character are escaped, `*` becomes
/// `[^/]*` and a `**` segment becomes `(/[^/]+)*`.
pub(super) fn pattern_filter(root: &str, pattern: &WritePattern) -> Result<Filter, Rejected> {
    if !valid_path_text(root) || !valid_path_text(pattern.as_str()) {
        return Err(Rejected);
    }
    let segments: Vec<PatternSegment<'_>> = pattern.segments().collect();
    let literal = |segment: &PatternSegment<'_>| matches!(segment, PatternSegment::Glob(glob) if !glob.contains('*'));
    let names = |segments: &[PatternSegment<'_>]| -> Vec<String> {
        segments
            .iter()
            .filter_map(|segment| match segment {
                PatternSegment::Glob(glob) => Some((*glob).to_string()),
                PatternSegment::AnyDepth => None,
            })
            .collect()
    };
    if segments.iter().all(literal) {
        return Ok(Filter::Literal(join(root, &names(&segments).join("/"))));
    }
    if let Some((PatternSegment::AnyDepth, prefix)) = segments.split_last()
        && prefix.iter().all(literal)
    {
        return Ok(Filter::Subpath(join(root, &names(prefix).join("/"))));
    }
    let mut regex = format!("^{}", regex_escape(root));
    for segment in &segments {
        match segment {
            PatternSegment::AnyDepth => regex.push_str("(/[^/]+)*"),
            PatternSegment::Glob(glob) => {
                regex.push('/');
                for character in glob.chars() {
                    if character == '*' {
                        regex.push_str("[^/]*");
                    } else {
                        regex.push_str(&regex_escape(&character.to_string()));
                    }
                }
            }
        }
    }
    regex.push('$');
    Ok(Filter::Regex(regex))
}

pub(super) fn render_write_rules(
    allowed: &[Filter],
    workspaces: &[String],
    deny_message: &str,
) -> Result<String, Rejected> {
    let mut builder = String::new();
    builder.push_str("; OTTO-DYNAMIC-WRITE-BEGIN\n");
    write_rule(&mut builder, "allow", "file-write*", allowed, None)?;
    // Git runs hooks and the configuration's program settings outside the
    // sandbox, so these workspace paths are read-only. Seatbelt applies the
    // last matching rule: the deny must follow the workspace allow above (a
    // probe on macOS 27.2 showed the same denies placed before it had no
    // effect). The rules are emitted whether or not the paths exist, and no
    // setting turns them off.
    let protected: Vec<Filter> = workspaces
        .iter()
        .flat_map(|workspace| protected_workspace_filters(workspace))
        .collect();
    write_rule(
        &mut builder,
        "deny",
        "file-write*",
        &protected,
        Some(deny_message),
    )?;
    builder.push_str("; OTTO-DYNAMIC-WRITE-END");
    Ok(builder)
}

/// The write-denied filters of one workspace: the fixed git paths, then the
/// git directory program settings below `.git/modules` and `.git/worktrees`,
/// then the workspace identity files.
fn protected_workspace_filters(workspace: &str) -> Vec<Filter> {
    let literal_or_subpath = |(name, subpath): &(&str, bool)| {
        let path = join(workspace, name);
        if *subpath {
            Filter::Subpath(path)
        } else {
            Filter::Literal(path)
        }
    };
    let mut filters: Vec<Filter> = otto_workspace::git_read_only::GIT_READ_ONLY
        .iter()
        .map(literal_or_subpath)
        .collect();
    filters.extend(GIT_DIR_PROGRAM_SETTINGS.iter().map(|(prefix, pattern)| {
        Filter::SubpathMatching {
            root: join(workspace, prefix),
            pattern,
        }
    }));
    filters.extend(
        otto_workspace::identity::READ_ONLY_PATHS
            .iter()
            .map(literal_or_subpath),
    );
    filters
}

pub(super) fn render_network_rules(
    network: NetworkMode,
    policy: &crate::network::NetworkPolicy,
) -> Result<String, Rejected> {
    if !policy.valid() || (network != NetworkMode::Filtered && policy != &Default::default()) {
        return Err(Rejected);
    }
    Ok(match network {
        NetworkMode::Filtered => filtered_rules(policy)?,
        NetworkMode::Deny => "; OTTO-DYNAMIC-NETWORK-BEGIN\n; OTTO-DYNAMIC-NETWORK-END".to_string(),
        NetworkMode::Allow => [
            "; OTTO-DYNAMIC-NETWORK-BEGIN",
            "(allow mach-lookup",
            "  (global-name \"com.apple.mDNSResponder\"))",
            // getaddrinfo on current macOS connects this exact resolver socket
            // directly (observed via sandbox-exec bisection on macOS 26), in
            // addition to the mDNSResponder mach broker above; without this
            // literal exception, network = "allow" cannot resolve hostnames.
            "(allow network-outbound",
            "  (remote ip)",
            "  (remote unix-socket (path \"/private/var/run/mDNSResponder\")))",
            // A TLS client inside the sandbox evaluates server certificates
            // through the Security framework, which brokers to trustd. Without
            // these exact services it fails with an opaque trust error such as
            // "x509: OSStatus -26276" even though the CA bundle is readable.
            "(allow mach-lookup",
            "  (global-name \"com.apple.trustd\")",
            "  (global-name \"com.apple.trustd.agent\"))",
            "(allow network-bind",
            "  (local ip))",
            "(allow network-inbound",
            "  (local ip))",
            "; OTTO-DYNAMIC-NETWORK-END",
        ]
        .join("\n"),
    })
}

fn filtered_rules(policy: &crate::network::NetworkPolicy) -> Result<String, Rejected> {
    // Probes have no proxy parameter and therefore acquire no proxy exception.
    // The service port is supplied by the driver, never by the child.
    let mut rules = vec![
        "; OTTO-DYNAMIC-NETWORK-BEGIN".to_owned(),
        "(if (param \"OTTO_PROXY\") (allow network-outbound (remote tcp (param \"OTTO_PROXY\"))))".into(),
        "(allow mach-lookup (global-name \"com.apple.trustd\") (global-name \"com.apple.trustd.agent\"))".into(),
    ];
    if policy.allow_local_binding {
        rules.push("(allow network-bind network-inbound (local tcp \"localhost:*\"))".into());
    }
    for port in &policy.allowed_local_ports {
        rules.push(format!(
            "(allow network-outbound (remote tcp \"localhost:{port}\"))"
        ));
    }
    for path in &policy.allowed_unix_sockets {
        rules.push(format!(
            "(allow network-outbound (remote unix-socket (path {})))",
            string_literal(path)?
        ));
    }
    rules.push("; OTTO-DYNAMIC-NETWORK-END".into());
    Ok(rules.join("\n"))
}

pub(super) fn render_shell_rule(shell: &str) -> Result<String, Rejected> {
    let mut builder = String::new();
    builder.push_str("; OTTO-DYNAMIC-SHELL-BEGIN\n");
    write_rule(
        &mut builder,
        "allow",
        "file-read*",
        &[Filter::Literal(shell.to_string())],
        None,
    )?;
    builder.push_str("; OTTO-DYNAMIC-SHELL-END");
    Ok(builder)
}

/// Files below a git directory that git reads as program settings or hooks
/// outside the sandbox: `(prefix, regex)`. `prefix` is relative to the
/// workspace and becomes a `subpath`; `regex` is a constant Seatbelt regex
/// matched against the full path, and holds no workspace text.
///
/// - `.git/modules`, at any depth: files named `config`, `config.worktree` and
///   `commondir`, and every `hooks` directory with everything below it. These
///   belong to submodule git directories, whose names may contain `/`.
/// - `.git/worktrees`, at any depth: files named `config.worktree`.
///
/// `gitdir` and `commondir` below `.git/worktrees` stay writable because
/// `git worktree add` creates them, and nested `<dir>/.git` repositories are
/// not covered.
pub(super) const GIT_DIR_PROGRAM_SETTINGS: [(&str, &str); 3] = [
    (".git/modules", r"/(config|config\.worktree|commondir)$"),
    (".git/modules", r"/hooks(/|$)"),
    (".git/worktrees", r"/config\.worktree$"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Filter {
    /// `(literal "<path>")`
    Literal(String),
    /// `(subpath "<path>")`
    Subpath(String),
    /// `(require-all (subpath "<root>") (regex #"<pattern>"))`. The pattern is
    /// a constant, so no untrusted text is ever embedded in a regex.
    SubpathMatching { root: String, pattern: &'static str },
    /// `(regex #"^<directory>/<leaf_prefix>")`: every path whose first
    /// component below `directory` starts with `leaf_prefix`. `directory` is
    /// escaped by [`regex_escape`]; `leaf_prefix` is a constant without regex
    /// metacharacters.
    RegexPrefix {
        directory: String,
        leaf_prefix: &'static str,
    },
    /// `(regex #"<regex>")`, built only by [`pattern_filter`], which escapes
    /// every character it takes from a path or a pattern.
    Regex(String),
}

impl Filter {
    fn render(&self) -> Result<String, Rejected> {
        Ok(match self {
            Self::Literal(path) => format!("(literal {})", string_literal(path)?),
            Self::Subpath(path) => format!("(subpath {})", string_literal(path)?),
            Self::SubpathMatching { root, pattern } => {
                debug_assert!(!pattern.contains(['"', '\n']));
                format!(
                    "(require-all (subpath {}) (regex #\"{pattern}\"))",
                    string_literal(root)?
                )
            }
            Self::RegexPrefix {
                directory,
                leaf_prefix,
            } => {
                if !valid_path_text(directory) {
                    return Err(Rejected);
                }
                format!("(regex #\"^{}/{leaf_prefix}\")", regex_escape(directory))
            }
            Self::Regex(regex) => {
                if !valid_path_text(regex) {
                    return Err(Rejected);
                }
                format!("(regex #\"{regex}\")")
            }
        })
    }
}

/// Writes one `(allow …)` or `(deny …)` form. An empty filter list is a
/// rejection: an operation with no filter would apply to everything.
fn write_rule(
    builder: &mut String,
    action: &str,
    operation: &str,
    filters: &[Filter],
    message: Option<&str>,
) -> Result<(), Rejected> {
    if filters.is_empty() {
        return Err(Rejected);
    }
    builder.push('(');
    builder.push_str(action);
    builder.push(' ');
    builder.push_str(operation);
    builder.push('\n');
    for filter in filters {
        builder.push_str("  ");
        builder.push_str(&filter.render()?);
        builder.push('\n');
    }
    if let Some(message) = message {
        builder.push_str("  ");
        builder.push_str(message);
        builder.push('\n');
    }
    builder.push_str(")\n");
    Ok(())
}

/// Quotes `value` as a Scheme string. Only `\` and `"` need escaping, and
/// [`valid_path_text`] has already excluded every character that could end a
/// line or a comment.
pub(super) fn string_literal(value: &str) -> Result<String, Rejected> {
    if !valid_path_text(value) {
        return Err(Rejected);
    }
    let mut builder = String::with_capacity(value.len() + 2);
    builder.push('"');
    for character in value.chars() {
        if character == '\\' || character == '"' {
            builder.push('\\');
        }
        builder.push(character);
    }
    builder.push('"');
    Ok(builder)
}

/// Escapes `value` for a Seatbelt `#"..."` regex: each regex metacharacter
/// `\ . + * ? ( ) [ ] { } | ^ $` gets a backslash, and `"` is written `\"`.
/// [`valid_path_text`] has already excluded control characters.
pub(super) fn regex_escape(value: &str) -> String {
    let mut builder = String::with_capacity(value.len() + 8);
    for character in value.chars() {
        if matches!(
            character,
            '\\' | '.'
                | '+'
                | '*'
                | '?'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '|'
                | '^'
                | '$'
                | '"'
        ) {
            builder.push('\\');
        }
        builder.push(character);
    }
    builder
}
