//! The `[server]` table and its resolution.

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{ConfigError, duration, paths};

const DEFAULT_SERVER_SOCKET: &str = "~/.otto/otto.sock";
/// How long a session with nothing running stays open, unless
/// `[server].session_idle_timeout` says otherwise.
pub const DEFAULT_SESSION_IDLE_TIMEOUT: &str = "30m";
/// How many sessions one `otto serve` process keeps open, unless
/// `[server].max_open_sessions` says otherwise.
pub const DEFAULT_MAX_OPEN_SESSIONS: i64 = 64;
/// The shortest time between the starts of two event log syncs of one turn,
/// unless `[server].event_sync_interval` says otherwise.
pub const DEFAULT_EVENT_SYNC_INTERVAL: &str = "50ms";
/// How long an ended event log segment is kept, unless
/// `[server].event_retention` says otherwise.
pub const DEFAULT_EVENT_RETENTION: &str = "168h";

/// The `[server]` table.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    #[serde(default)]
    pub socket: String,
    #[serde(default)]
    pub listen: String,
    /// PEM file with the TLS certificate chain for the TCP listener. Set together with `tls_key`.
    #[serde(default)]
    pub tls_cert: String,
    /// PEM file with the private key matching `tls_cert`.
    #[serde(default)]
    pub tls_key: String,
    /// Directories, besides the startup workspace, a client may open. Empty
    /// by default, which admits only the startup workspace.
    #[serde(default)]
    pub workspace_roots: Vec<String>,
    /// How long `otto serve` keeps a session that has nothing running, as a
    /// duration (`"30m"`, `"2h"`). Absent applies
    /// [`DEFAULT_SESSION_IDLE_TIMEOUT`]; `"0"` keeps idle sessions open until
    /// a client closes them.
    pub session_idle_timeout: Option<String>,
    /// How many sessions one `otto serve` process keeps open, closing the
    /// least recently used idle ones above it. Absent applies
    /// [`DEFAULT_MAX_OPEN_SESSIONS`]; `0` keeps every session open.
    pub max_open_sessions: Option<i64>,
    /// The shortest time between the starts of two `sync_all` calls on one
    /// turn's event log segment, as a duration (`"50ms"`, `"1s"`). Events
    /// become readable only after a sync, so this is also the longest
    /// batching delay before an event is readable. Absent applies
    /// [`DEFAULT_EVENT_SYNC_INTERVAL`]; `"0"` syncs as soon as an event is
    /// pending.
    pub event_sync_interval: Option<String>,
    /// How long `otto serve` keeps an ended event log segment, measured from
    /// its last modification, as a duration (`"168h"`). Older segments are
    /// deleted when a turn starts in the session. Absent applies
    /// [`DEFAULT_EVENT_RETENTION`]; `"0"` keeps every segment.
    pub event_retention: Option<String>,
}

/// The TLS files for the TCP listener, with `~` expanded. Both paths are set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerTls {
    pub cert_path: String,
    pub key_path: String,
}

/// The resolved `[server]` configuration for one process. Exactly one of
/// `listen` and `socket` is set: a non-empty `listen` means the server binds
/// the TCP address and serves no Unix socket. `tls` is `Some` when
/// `[server].tls_cert` and `[server].tls_key` are both set. Only a TCP
/// listener applies it: the native layer ignores it when only the Unix socket
/// is served, and it decides whether a non-loopback address is allowed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerRuntime {
    /// Absolute path, when set.
    pub socket: String,
    /// `host:port`, when set.
    pub listen: String,
    /// TLS files for the TCP listener, when both are configured.
    pub tls: Option<ServerTls>,
    /// `workspace_roots` with `~` expanded, in file order. Not yet
    /// canonicalized: `otto-core` does no filesystem
    /// access, so the native caller resolves symlinks and checks each entry
    /// is an existing directory.
    pub workspace_roots: Vec<String>,
    /// How long a session with nothing running stays open. `None` disables
    /// idle eviction: `otto serve` then keeps every session until a client
    /// closes it.
    pub session_idle_timeout: Option<Duration>,
    /// How many sessions one process keeps open, closing the least recently
    /// used idle ones above it. `None` means no cap.
    pub max_open_sessions: Option<usize>,
    /// The shortest time between the starts of two event log syncs of one
    /// turn. [`Duration::ZERO`] means no minimum gap.
    pub event_sync_interval: Duration,
    /// How long an ended event log segment is kept. `None` keeps every
    /// segment.
    pub event_retention: Option<Duration>,
}

/// Picks the listener: `listen_override` (`--listen`) > `socket_override`
/// (`--socket`) > `file.server.listen` > `file.server.socket` >
/// `DEFAULT_SERVER_SOCKET`. A relative socket path is only cleaned, not
/// resolved against a directory; the native caller resolves it against the
/// process working directory.
pub fn resolve_server(
    file: &super::File,
    env: &HashMap<String, String>,
    socket_override: &str,
    listen_override: &str,
) -> Result<ServerRuntime, ConfigError> {
    let mut runtime = if !listen_override.is_empty() {
        ServerRuntime {
            listen: listen_override.to_string(),
            ..Default::default()
        }
    } else if !socket_override.is_empty() {
        resolve_socket(socket_override, env)?
    } else if !file.server.listen.is_empty() {
        ServerRuntime {
            listen: file.server.listen.clone(),
            ..Default::default()
        }
    } else if !file.server.socket.is_empty() {
        resolve_socket(&file.server.socket, env)?
    } else {
        resolve_socket(DEFAULT_SERVER_SOCKET, env)?
    };
    if let Some(forced) = file
        .policy
        .as_ref()
        .and_then(|p| p.force.get("server"))
        .and_then(toml::Value::as_table)
    {
        if let Some(socket) = forced.get("socket").and_then(toml::Value::as_str) {
            let expected = if socket.is_empty() {
                String::new()
            } else {
                resolve_socket(socket, env)?.socket
            };
            if runtime.socket != expected {
                return Err(ConfigError::new(
                    "server socket is forced by managed policy",
                ));
            }
        }
        if forced
            .get("listen")
            .and_then(toml::Value::as_str)
            .is_some_and(|listen| runtime.listen != listen)
        {
            return Err(ConfigError::new(
                "server listener is forced by managed policy",
            ));
        }
    }
    runtime.workspace_roots = file
        .server
        .workspace_roots
        .iter()
        .map(|root| paths::expand_tilde(root, env, "workspace root"))
        .collect::<Result<_, _>>()?;
    runtime.tls = resolve_tls(&file.server.tls_cert, &file.server.tls_key, env)?;
    runtime.session_idle_timeout =
        resolve_session_idle_timeout(file.server.session_idle_timeout.as_deref())?;
    runtime.max_open_sessions = resolve_max_open_sessions(file.server.max_open_sessions)?;
    runtime.event_sync_interval = resolve_event_duration(
        "event_sync_interval",
        file.server.event_sync_interval.as_deref(),
        DEFAULT_EVENT_SYNC_INTERVAL,
    )?
    .unwrap_or(Duration::ZERO);
    runtime.event_retention = resolve_event_duration(
        "event_retention",
        file.server.event_retention.as_deref(),
        DEFAULT_EVENT_RETENTION,
    )?;
    Ok(runtime)
}

/// The TLS files for the TCP listener. Both unset is `None`; setting only one
/// is an error.
fn resolve_tls(
    tls_cert: &str,
    tls_key: &str,
    env: &HashMap<String, String>,
) -> Result<Option<ServerTls>, ConfigError> {
    match (tls_cert.is_empty(), tls_key.is_empty()) {
        (true, true) => Ok(None),
        (false, false) => Ok(Some(ServerTls {
            cert_path: paths::expand_tilde(tls_cert, env, "server tls_cert")?,
            key_path: paths::expand_tilde(tls_key, env, "server tls_key")?,
        })),
        _ => Err(ConfigError::new(
            "[server].tls_cert and [server].tls_key must be set together",
        )),
    }
}

/// The idle window `otto serve` applies. An absent setting is
/// [`DEFAULT_SESSION_IDLE_TIMEOUT`]; `"0"` turns idle eviction off.
fn resolve_session_idle_timeout(configured: Option<&str>) -> Result<Option<Duration>, ConfigError> {
    let configured = configured.unwrap_or(DEFAULT_SESSION_IDLE_TIMEOUT);
    let nanos = duration::parse_go_duration(configured)
        .map_err(|error| ConfigError::new(format!("invalid session_idle_timeout: {error}")))?;
    if nanos < 0 {
        return Err(ConfigError::new(
            "invalid session_idle_timeout: must not be negative",
        ));
    }
    Ok(u64::try_from(nanos)
        .ok()
        .filter(|nanos| *nanos > 0)
        .map(Duration::from_nanos))
}

/// The open-session cap `otto serve` applies. An absent setting is
/// [`DEFAULT_MAX_OPEN_SESSIONS`]; `0` removes the cap.
fn resolve_max_open_sessions(configured: Option<i64>) -> Result<Option<usize>, ConfigError> {
    match configured.unwrap_or(DEFAULT_MAX_OPEN_SESSIONS) {
        0 => Ok(None),
        cap if cap < 0 => Err(ConfigError::new(
            "invalid max_open_sessions: must not be negative",
        )),
        cap => Ok(Some(cap as usize)),
    }
}

/// A non-negative duration setting of the event log. An absent setting is
/// `default`; a zero duration resolves to `None`, which each caller reads as
/// its own "no limit" or "no gap".
fn resolve_event_duration(
    key: &str,
    configured: Option<&str>,
    default: &str,
) -> Result<Option<Duration>, ConfigError> {
    let configured = configured.unwrap_or(default);
    let nanos = duration::parse_go_duration(configured)
        .map_err(|error| ConfigError::new(format!("invalid {key}: {error}")))?;
    if nanos < 0 {
        return Err(ConfigError::new(format!(
            "invalid {key}: must not be negative"
        )));
    }
    Ok(u64::try_from(nanos)
        .ok()
        .filter(|nanos| *nanos > 0)
        .map(Duration::from_nanos))
}

fn resolve_socket(
    socket: &str,
    env: &HashMap<String, String>,
) -> Result<ServerRuntime, ConfigError> {
    Ok(ServerRuntime {
        socket: paths::expand_tilde(socket, env, "server socket")?,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::File;

    fn env(home: &str) -> HashMap<String, String> {
        let mut env = HashMap::new();
        env.insert("HOME".to_string(), home.to_string());
        env
    }

    #[test]
    fn socket_override_wins_over_file() {
        let mut file = File::default();
        file.server.socket = "/file/otto.sock".into();
        let runtime =
            resolve_server(&file, &env("/home"), "/override/otto.sock", "").expect("resolve");
        assert_eq!(
            runtime,
            ServerRuntime {
                socket: "/override/otto.sock".into(),
                listen: String::new(),
                tls: None,
                workspace_roots: Vec::new(),
                session_idle_timeout: Some(Duration::from_secs(30 * 60)),
                max_open_sessions: Some(64),
                event_sync_interval: Duration::from_millis(50),
                event_retention: Some(Duration::from_secs(168 * 60 * 60)),
            }
        );
    }

    #[test]
    fn file_wins_over_default() {
        let mut file = File::default();
        file.server.socket = "/file/otto.sock".into();
        let runtime = resolve_server(&file, &env("/home"), "", "").expect("resolve");
        assert_eq!(runtime.socket, "/file/otto.sock");
    }

    #[test]
    fn default_expands_tilde_to_env_home() {
        let runtime = resolve_server(&File::default(), &env("/home"), "", "").expect("resolve");
        assert_eq!(runtime.socket, "/home/.otto/otto.sock");
    }

    #[test]
    fn tilde_with_no_home_errors() {
        assert!(resolve_server(&File::default(), &HashMap::new(), "", "").is_err());
    }

    #[test]
    fn plain_absolute_path_is_cleaned_unchanged() {
        let mut file = File::default();
        file.server.socket = "/x/y/../otto.sock".into();
        let runtime = resolve_server(&file, &env("/home"), "", "").expect("resolve");
        assert_eq!(runtime.socket, "/x/otto.sock");
    }

    #[test]
    fn listen_override_wins_over_everything() {
        let mut file = File::default();
        file.server.socket = "/file/otto.sock".into();
        file.server.listen = "127.0.0.1:1".into();
        let runtime = resolve_server(&file, &env("/home"), "/override/otto.sock", "127.0.0.1:2")
            .expect("resolve");
        assert_eq!(
            runtime,
            ServerRuntime {
                socket: String::new(),
                listen: "127.0.0.1:2".into(),
                tls: None,
                workspace_roots: Vec::new(),
                session_idle_timeout: Some(Duration::from_secs(30 * 60)),
                max_open_sessions: Some(64),
                event_sync_interval: Duration::from_millis(50),
                event_retention: Some(Duration::from_secs(168 * 60 * 60)),
            }
        );
    }

    #[test]
    fn socket_override_wins_over_file_listen() {
        let mut file = File::default();
        file.server.listen = "127.0.0.1:1".into();
        let runtime =
            resolve_server(&file, &env("/home"), "/override/otto.sock", "").expect("resolve");
        assert_eq!(
            runtime,
            ServerRuntime {
                socket: "/override/otto.sock".into(),
                listen: String::new(),
                tls: None,
                workspace_roots: Vec::new(),
                session_idle_timeout: Some(Duration::from_secs(30 * 60)),
                max_open_sessions: Some(64),
                event_sync_interval: Duration::from_millis(50),
                event_retention: Some(Duration::from_secs(168 * 60 * 60)),
            }
        );
    }

    #[test]
    fn file_listen_wins_over_file_socket_and_leaves_socket_empty() {
        let mut file = File::default();
        file.server.socket = "/file/otto.sock".into();
        file.server.listen = "127.0.0.1:1".into();
        let runtime = resolve_server(&file, &env("/home"), "", "").expect("resolve");
        assert_eq!(
            runtime,
            ServerRuntime {
                socket: String::new(),
                listen: "127.0.0.1:1".into(),
                tls: None,
                workspace_roots: Vec::new(),
                session_idle_timeout: Some(Duration::from_secs(30 * 60)),
                max_open_sessions: Some(64),
                event_sync_interval: Duration::from_millis(50),
                event_retention: Some(Duration::from_secs(168 * 60 * 60)),
            }
        );
    }

    #[test]
    fn file_listen_needs_no_home() {
        let mut file = File::default();
        file.server.listen = "127.0.0.1:1".into();
        let runtime = resolve_server(&file, &HashMap::new(), "", "").expect("resolve");
        assert_eq!(runtime.listen, "127.0.0.1:1");
    }

    #[test]
    fn rejects_unknown_fields() {
        let err = super::super::parse("[server]\nsocket = \"/x/otto.sock\"\nunknown = true\n")
            .unwrap_err();
        assert!(err.to_string().contains("unknown"), "{err}");
    }

    #[test]
    fn workspace_roots_default_to_empty() {
        assert!(File::default().server.workspace_roots.is_empty());
        let runtime = resolve_server(&File::default(), &env("/home"), "", "").expect("resolve");
        assert!(runtime.workspace_roots.is_empty());
    }

    #[test]
    fn workspace_roots_parse_from_toml() {
        let file = super::super::parse("[server]\nworkspace_roots = [\"/a\", \"~/Work\"]\n")
            .expect("parse");
        assert_eq!(
            file.server.workspace_roots,
            vec!["/a".to_string(), "~/Work".to_string()]
        );
    }

    #[test]
    fn workspace_roots_expand_tilde_like_the_socket() {
        let mut file = File::default();
        file.server.workspace_roots = vec!["/a".into(), "~/Work".into()];
        let runtime = resolve_server(&file, &env("/home"), "", "").expect("resolve");
        assert_eq!(
            runtime.workspace_roots,
            vec!["/a".to_string(), "/home/Work".to_string()]
        );
    }

    #[test]
    fn workspace_roots_tilde_with_no_home_errors() {
        let mut file = File::default();
        file.server.socket = "/tmp/otto.sock".into();
        assert!(resolve_server(&file, &HashMap::new(), "", "").is_ok());
        file.server.workspace_roots = vec!["~/Work".into()];
        let error = resolve_server(&file, &HashMap::new(), "", "").unwrap_err();
        assert_eq!(
            error.to_string(),
            "resolve home directory for workspace root \"~/Work\""
        );
    }

    #[test]
    fn session_lifetime_defaults_are_on() {
        assert_eq!(File::default().server.session_idle_timeout, None);
        assert_eq!(File::default().server.max_open_sessions, None);
        let runtime = resolve_server(&File::default(), &env("/home"), "", "").expect("resolve");
        assert_eq!(
            runtime.session_idle_timeout,
            Some(Duration::from_secs(30 * 60))
        );
        assert_eq!(runtime.max_open_sessions, Some(64));
    }

    #[test]
    fn session_lifetime_settings_parse_from_toml() {
        let file =
            super::super::parse("[server]\nsession_idle_timeout = \"2h\"\nmax_open_sessions = 8\n")
                .expect("parse");
        let runtime = resolve_server(&file, &env("/home"), "", "").expect("resolve");
        assert_eq!(
            runtime.session_idle_timeout,
            Some(Duration::from_secs(2 * 60 * 60))
        );
        assert_eq!(runtime.max_open_sessions, Some(8));
    }

    #[test]
    fn zero_turns_one_session_lifetime_limit_off_at_a_time() {
        let mut file = File::default();
        file.server.session_idle_timeout = Some("0".into());
        let runtime = resolve_server(&file, &env("/home"), "", "").expect("resolve");
        assert_eq!(runtime.session_idle_timeout, None);
        assert_eq!(runtime.max_open_sessions, Some(64));

        file.server.session_idle_timeout = None;
        file.server.max_open_sessions = Some(0);
        let runtime = resolve_server(&file, &env("/home"), "", "").expect("resolve");
        assert_eq!(
            runtime.session_idle_timeout,
            Some(Duration::from_secs(30 * 60))
        );
        assert_eq!(runtime.max_open_sessions, None);
    }

    #[test]
    fn session_lifetime_settings_reject_bad_values() {
        for (timeout, cap) in [
            (Some("30 minutes"), None),
            (Some(""), None),
            (Some("-5m"), None),
            (None, Some(-1)),
        ] {
            let mut file = File::default();
            file.server.session_idle_timeout = timeout.map(str::to_string);
            file.server.max_open_sessions = cap;
            let error = resolve_server(&file, &env("/home"), "", "").unwrap_err();
            let field = if timeout.is_some() {
                "session_idle_timeout"
            } else {
                "max_open_sessions"
            };
            assert!(error.to_string().contains(field), "{error}");
        }
    }

    #[test]
    fn event_log_settings_default_to_50ms_and_168h() {
        assert_eq!(File::default().server.event_sync_interval, None);
        assert_eq!(File::default().server.event_retention, None);
        let runtime = resolve_server(&File::default(), &env("/home"), "", "").expect("resolve");
        assert_eq!(runtime.event_sync_interval, Duration::from_millis(50));
        assert_eq!(
            runtime.event_retention,
            Some(Duration::from_secs(168 * 60 * 60))
        );
    }

    #[test]
    fn event_log_settings_parse_from_toml() {
        let file = super::super::parse(
            "[server]\nevent_sync_interval = \"1s\"\nevent_retention = \"36h\"\n",
        )
        .expect("parse");
        let runtime = resolve_server(&file, &env("/home"), "", "").expect("resolve");
        assert_eq!(runtime.event_sync_interval, Duration::from_secs(1));
        assert_eq!(
            runtime.event_retention,
            Some(Duration::from_secs(36 * 60 * 60))
        );
    }

    #[test]
    fn zero_event_log_settings_mean_no_gap_and_keep_everything() {
        let mut file = File::default();
        file.server.event_sync_interval = Some("0".into());
        let runtime = resolve_server(&file, &env("/home"), "", "").expect("resolve");
        assert_eq!(runtime.event_sync_interval, Duration::ZERO);
        assert_eq!(
            runtime.event_retention,
            Some(Duration::from_secs(168 * 60 * 60)),
            "one key's zero leaves the other at its default"
        );

        file.server.event_sync_interval = None;
        file.server.event_retention = Some("0".into());
        let runtime = resolve_server(&file, &env("/home"), "", "").expect("resolve");
        assert_eq!(runtime.event_sync_interval, Duration::from_millis(50));
        assert_eq!(runtime.event_retention, None);
    }

    #[test]
    fn event_log_settings_reject_bad_values() {
        for (sync, retention) in [
            (Some("50 ms"), None),
            (Some(""), None),
            (Some("-1ms"), None),
            (None, Some("7 days")),
            (None, Some("")),
            (None, Some("-1h")),
        ] {
            let mut file = File::default();
            file.server.event_sync_interval = sync.map(str::to_string);
            file.server.event_retention = retention.map(str::to_string);
            let error = resolve_server(&file, &env("/home"), "", "").unwrap_err();
            let field = if sync.is_some() {
                "event_sync_interval"
            } else {
                "event_retention"
            };
            assert!(error.to_string().contains(field), "{error}");
        }
    }

    #[test]
    fn tls_defaults_to_none() {
        let runtime = resolve_server(&File::default(), &env("/home"), "", "").expect("resolve");
        assert_eq!(runtime.tls, None);
    }

    #[test]
    fn tls_files_parse_from_toml_and_expand_tilde() {
        let file = super::super::parse(
            "[server]\nlisten = \"0.0.0.0:8443\"\ntls_cert = \"~/certs/otto.pem\"\ntls_key = \"/etc/otto/key.pem\"\n",
        )
        .expect("parse");
        let runtime = resolve_server(&file, &env("/home"), "", "").expect("resolve");
        assert_eq!(
            runtime.tls,
            Some(ServerTls {
                cert_path: "/home/certs/otto.pem".into(),
                key_path: "/etc/otto/key.pem".into(),
            })
        );
    }

    #[test]
    fn tls_cert_without_key_is_an_error_naming_both_fields() {
        let mut file = File::default();
        file.server.tls_cert = "/etc/otto/cert.pem".into();
        let error = resolve_server(&file, &env("/home"), "", "")
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("tls_cert") && error.contains("tls_key"),
            "{error}"
        );
    }

    #[test]
    fn tls_key_without_cert_is_an_error_naming_both_fields() {
        let mut file = File::default();
        file.server.tls_key = "/etc/otto/key.pem".into();
        let error = resolve_server(&file, &env("/home"), "", "")
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("tls_cert") && error.contains("tls_key"),
            "{error}"
        );
    }

    #[test]
    fn tls_tilde_with_no_home_errors() {
        let mut file = File::default();
        file.server.listen = "0.0.0.0:8443".into();
        file.server.tls_cert = "/etc/otto/cert.pem".into();
        file.server.tls_key = "~/key.pem".into();
        assert!(resolve_server(&file, &HashMap::new(), "", "").is_err());
    }

    #[test]
    fn managed_socket_cannot_be_shadowed_by_a_listen_flag_or_lower_layer() {
        let mut file = super::super::parse("[server]\nlisten='127.0.0.1:4321'").unwrap();
        let policy: super::super::layered::ManagedPolicy =
            toml::from_str("[force.server]\nsocket='/managed/otto.sock'").unwrap();
        file.server.socket = "/managed/otto.sock".into();
        file.policy = Some(policy);
        assert!(resolve_server(&file, &HashMap::new(), "", "").is_err());
        file.server.listen.clear();
        assert!(resolve_server(&file, &HashMap::new(), "", "").is_ok());
        assert!(resolve_server(&file, &HashMap::new(), "", "127.0.0.1:4321").is_err());
        assert!(resolve_server(&file, &HashMap::new(), "/other.sock", "").is_err());
    }

    #[test]
    fn managed_listen_accepts_the_forced_address_and_rejects_another() {
        let mut file = super::super::parse("[server]\nlisten='127.0.0.1:4321'").unwrap();
        file.policy = Some(toml::from_str("[force.server]\nlisten='127.0.0.1:4321'").unwrap());
        let runtime = resolve_server(&file, &HashMap::new(), "", "").unwrap();
        assert_eq!(runtime.listen, "127.0.0.1:4321");
        assert_eq!(
            resolve_server(&file, &HashMap::new(), "", "127.0.0.1:9999")
                .unwrap_err()
                .to_string(),
            "server listener is forced by managed policy"
        );
    }
}
