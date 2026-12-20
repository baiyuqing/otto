//! Process environment capture and parsing, the environment snapshot, home
//! resolution, configuration loading, the schedule and workflow stores and the
//! configuration environment.
//!
//! The ceilings are the values `startup.rs` documents: capture accepts at most
//! 524288 entries (`1 << 19`) and 16 MiB in total; lookup accepts names of at
//! most 4096 bytes (`4 << 10`), entries of at most 1 MiB (`1 << 20`), at most
//! 262144 distinct names (`1 << 18`) and at most 8 MiB (`8 << 20`) of names
//! and values. The tests spell the numbers out rather than reading the
//! constants, so a changed constant fails them.

use super::*;
use otto_config::ProviderEntry;

const TOO_LARGE: &str = "process environment snapshot is too large";
const MIB: usize = 1 << 20;

fn lookup(pairs: &[(&str, &str)]) -> EnvironmentLookup {
    pairs
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

/// `name=` followed by `value_len` bytes of `v`.
fn entry(name: &str, value_len: usize) -> Vec<u8> {
    let mut entry = Vec::with_capacity(name.len() + 1 + value_len);
    entry.extend_from_slice(name.as_bytes());
    entry.push(b'=');
    entry.resize(name.len() + 1 + value_len, b'v');
    entry
}

fn text(path: &Path) -> &str {
    path.to_str().expect("UTF-8 temporary path")
}

// ---- capture_environment ----

#[test]
fn capture_environment_returns_a_bounded_snapshot_unchanged() {
    let snapshot = vec![
        b"PATH=/usr/bin:/bin".to_vec(),
        b"LANG=C".to_vec(),
        b"\xffnot-utf8".to_vec(),
    ];
    assert_eq!(capture_environment(snapshot.clone()), Ok(snapshot));
    assert_eq!(capture_environment(Vec::new()), Ok(Vec::new()));
}

#[test]
fn capture_environment_accepts_524288_entries_and_refuses_one_more() {
    let at_limit = vec![Vec::new(); 524_288];
    assert_eq!(
        capture_environment(at_limit.clone()).map(|entries| entries.len()),
        Ok(524_288)
    );
    let mut over = at_limit;
    over.push(Vec::new());
    assert_eq!(capture_environment(over), Err(TOO_LARGE.to_string()));
}

#[test]
fn capture_environment_accepts_16_mib_and_refuses_one_byte_more() {
    let whole = vec![vec![b'a'; 16 * MIB]];
    assert_eq!(
        capture_environment(whole).map(|entries| entries[0].len()),
        Ok(16 * MIB)
    );
    let split = vec![vec![b'a'; 16 * MIB - 1], vec![b'b']];
    assert_eq!(
        capture_environment(split).map(|entries| entries.iter().map(Vec::len).collect::<Vec<_>>()),
        Ok(vec![16 * MIB - 1, 1])
    );
    let over = vec![vec![b'a'; 16 * MIB - 1], vec![b'b'; 2]];
    assert_eq!(capture_environment(over), Err(TOO_LARGE.to_string()));
    let single_over = vec![vec![b'a'; 16 * MIB + 1]];
    assert_eq!(capture_environment(single_over), Err(TOO_LARGE.to_string()));
}

// ---- environment_lookup ----

#[test]
fn environment_lookup_parses_valid_entries_and_skips_malformed_ones() {
    let snapshot = vec![
        b"PATH=/usr/bin:/bin".to_vec(),
        b"_UNDERSCORE=1".to_vec(),
        b"Mixed_Case9=two=equals".to_vec(),
        b"EMPTY=".to_vec(),
        b"DUP=first".to_vec(),
        b"DUP=second".to_vec(),
        b"NO_SEPARATOR".to_vec(),
        b"=no-name".to_vec(),
        b"1DIGIT=x".to_vec(),
        b"BAD-NAME=x".to_vec(),
        b"BAD NAME=x".to_vec(),
        b"NUL_VALUE=a\0b".to_vec(),
        b"BAD_UTF8=\xff".to_vec(),
    ];
    assert_eq!(
        environment_lookup(&snapshot),
        Ok(lookup(&[
            ("PATH", "/usr/bin:/bin"),
            ("_UNDERSCORE", "1"),
            ("Mixed_Case9", "two=equals"),
            ("EMPTY", ""),
            ("DUP", "second"),
        ]))
    );
    assert_eq!(environment_lookup(&[]), Ok(HashMap::new()));
}

#[test]
fn environment_lookup_accepts_a_4096_byte_name_and_skips_a_longer_one() {
    let at_limit = "N".repeat(4096);
    let over = "M".repeat(4097);
    let snapshot = vec![
        format!("{at_limit}=kept").into_bytes(),
        format!("{over}=dropped").into_bytes(),
    ];
    assert_eq!(
        environment_lookup(&snapshot),
        Ok(HashMap::from([(at_limit, "kept".to_string())]))
    );
}

#[test]
fn environment_lookup_accepts_a_1_mib_entry_and_skips_a_longer_one() {
    // `AT_LIMIT=` is 9 bytes and `OVER_LIMIT=` is 11 bytes.
    let at_limit = entry("AT_LIMIT", MIB - 9);
    let over = entry("OVER_LIMIT", MIB - 10);
    assert_eq!(at_limit.len(), MIB);
    assert_eq!(over.len(), MIB + 1);
    let parsed = environment_lookup(&[at_limit, over]).expect("bounded snapshot");
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed["AT_LIMIT"].len(), MIB - 9);
}

/// Eight entries of exactly 1 MiB: two-byte names and `MIB - 3`-byte values,
/// so each counts `MIB - 1` bytes and the eight count `8 MiB - 8`.
fn eight_full_entries() -> Vec<Vec<u8>> {
    (0..8)
        .map(|index| entry(&format!("A{index}"), MIB - 3))
        .collect()
}

#[test]
fn environment_lookup_accepts_8_mib_of_names_and_values() {
    let mut snapshot = eight_full_entries();
    snapshot.push(entry("Z0", 6));
    let parsed = environment_lookup(&snapshot).expect("exactly 8 MiB");
    assert_eq!(parsed.len(), 9);
    assert_eq!(parsed["Z0"], "vvvvvv");
    assert_eq!(parsed["A7"].len(), MIB - 3);
}

#[test]
fn environment_lookup_refuses_one_byte_over_8_mib() {
    let mut snapshot = eight_full_entries();
    snapshot.push(entry("Z0", 7));
    assert_eq!(environment_lookup(&snapshot), Err(TOO_LARGE.to_string()));
}

/// A repeated name counts only its latest value: replacing `A0` (`MIB - 1`
/// counted bytes) with an empty value (2 counted bytes) frees `MIB - 3` bytes,
/// which `Y0` with a `MIB - 5`-byte value then fills to exactly 8 MiB. With a
/// one-byte replacement value the same `Y0` is one byte over.
#[test]
fn environment_lookup_counts_only_the_latest_value_of_a_repeated_name() {
    let mut snapshot = eight_full_entries();
    snapshot.push(entry("Z0", 6));
    snapshot.push(entry("A0", 0));
    snapshot.push(entry("Y0", MIB - 5));
    let parsed = environment_lookup(&snapshot).expect("exactly 8 MiB after the replacement");
    assert_eq!(parsed.len(), 10);
    assert_eq!(parsed["A0"], "");
    assert_eq!(parsed["Y0"].len(), MIB - 5);

    let mut over = eight_full_entries();
    over.push(entry("Z0", 6));
    over.push(entry("A0", 1));
    over.push(entry("Y0", MIB - 5));
    assert_eq!(environment_lookup(&over), Err(TOO_LARGE.to_string()));
}

/// A repeated name at the ceiling replaces its value; a new name refuses the
/// whole snapshot.
#[test]
fn environment_lookup_refuses_a_262145th_distinct_name() {
    let mut snapshot: Vec<Vec<u8>> = (0..262_144)
        .map(|index| format!("V{index:06}=").into_bytes())
        .collect();
    snapshot.push(b"V000000=again".to_vec());
    let parsed = environment_lookup(&snapshot).expect("262144 distinct names");
    assert_eq!(parsed.len(), 262_144);
    assert_eq!(parsed["V000000"], "again");
    assert_eq!(parsed["V262143"], "");

    snapshot.push(b"W=extra".to_vec());
    assert_eq!(environment_lookup(&snapshot), Err(TOO_LARGE.to_string()));
}

// ---- environment_snapshot ----

#[test]
fn environment_snapshot_withholds_and_redacts_named_provider_variables() {
    let snapshot = environment_snapshot(
        &[
            b"GATEWAY_AUTH_VALUE=fixture-gateway-value".to_vec(),
            b"LANG=C".to_vec(),
        ],
        vec!["GATEWAY_AUTH_VALUE".to_string()],
    );
    assert_eq!(snapshot.entries(), Some(&["LANG=C".to_string()][..]));
    assert_eq!(
        snapshot.redaction_values(),
        ["fixture-gateway-value".to_string()]
    );
    assert!(snapshot.redactions_complete());
}

/// A rejected environment has no entries, keeps the redactions collected
/// before the rejection and reports them as incomplete.
#[test]
fn environment_snapshot_keeps_the_salvaged_redactions_of_a_rejected_environment() {
    let snapshot = environment_snapshot(
        &[
            b"OTTO_API_KEY=fixture-api-key".to_vec(),
            b"1INVALID=x".to_vec(),
        ],
        Vec::new(),
    );
    assert_eq!(snapshot.entries(), None);
    assert_eq!(snapshot.redaction_values(), ["fixture-api-key".to_string()]);
    assert!(!snapshot.redactions_complete());
}

// ---- resolve_home ----

#[test]
fn resolve_home_uses_an_absolute_home_variable_as_given() {
    assert_eq!(
        resolve_home(&lookup(&[("HOME", "/fixture/home")])),
        Ok("/fixture/home".to_string())
    );
}

#[test]
fn resolve_home_makes_a_relative_home_variable_absolute() {
    let expected = std::env::current_dir()
        .expect("current directory")
        .join("fixture-relative-home");
    assert_eq!(
        resolve_home(&lookup(&[("HOME", "fixture-relative-home")])),
        Ok(expected.to_string_lossy().into_owned())
    );
}

/// Without `HOME`, or with an empty one, the home directory is the passwd
/// entry of the current user. The test reads that entry only to compare it.
#[test]
fn resolve_home_falls_back_to_the_passwd_entry() {
    let passwd = nix::unistd::User::from_uid(nix::unistd::getuid())
        .ok()
        .flatten()
        .map(|user| user.dir.to_string_lossy().into_owned())
        .filter(|dir| !dir.is_empty());
    let expected = match passwd {
        Some(dir) if Path::new(&dir).is_absolute() => Ok(dir),
        Some(dir) => Ok(std::env::current_dir()
            .expect("current directory")
            .join(dir)
            .to_string_lossy()
            .into_owned()),
        None => Err("resolve home directory".to_string()),
    };
    assert_eq!(resolve_home(&HashMap::new()), expected);
    assert_eq!(resolve_home(&lookup(&[("HOME", "")])), expected);
}

// ---- load_config_for and load_config ----

fn write_user_config(home: &Path, text: &str) -> PathBuf {
    let path = home.join(".config/otto/config.toml");
    std::fs::create_dir_all(path.parent().expect("config directory")).expect("config directory");
    std::fs::write(&path, text).expect("user config");
    path
}

#[test]
fn load_config_for_reads_the_default_user_file_under_home() {
    let home = tempfile::tempdir().expect("home");
    let path = write_user_config(home.path(), "default_model = \"claude/fixture-model\"\n");
    let (loaded_path, file) = load_config_for("", false, text(home.path())).expect("user config");
    assert_eq!(loaded_path, path.display().to_string());
    assert_eq!(file.default_model, "claude/fixture-model");
    assert_eq!(file.user_source.as_deref(), Some(loaded_path.as_str()));
}

#[test]
fn load_config_for_reads_an_explicit_path_and_requires_it_to_exist() {
    let home = tempfile::tempdir().expect("home");
    let explicit = home.path().join("custom.toml");
    std::fs::write(&explicit, "default_model = \"claude/explicit-model\"\n").expect("config");
    let (loaded_path, file) =
        load_config_for(text(&explicit), true, text(home.path())).expect("explicit config");
    assert_eq!(loaded_path, text(&explicit));
    assert_eq!(file.default_model, "claude/explicit-model");

    let missing = home.path().join("missing.toml");
    assert_eq!(
        load_config_for(text(&missing), true, text(home.path())),
        Err("user configuration is unavailable".to_string())
    );
}

#[test]
fn load_config_for_treats_a_missing_implicit_file_as_empty() {
    let home = tempfile::tempdir().expect("home");
    let (loaded_path, file) = load_config_for("", false, text(home.path())).expect("empty config");
    assert_eq!(
        loaded_path,
        home.path()
            .join(".config/otto/config.toml")
            .display()
            .to_string()
    );
    assert_eq!(file.default_model, "");
    assert!(file.providers.is_empty());
}

#[test]
fn load_config_layers_the_user_file_for_the_workspace() {
    let home = tempfile::tempdir().expect("home");
    let workspace = tempfile::tempdir().expect("workspace");
    let path = write_user_config(home.path(), "default_model = \"claude/fixture-model\"\n");
    let (loaded_path, file) =
        load_config("", false, text(workspace.path()), text(home.path())).expect("config");
    assert_eq!(loaded_path, text(&path));
    assert_eq!(file.default_model, "claude/fixture-model");
    assert_eq!(file.user_source.as_deref(), Some(text(&path)));
    // The workspace is not trusted for project executables.
    assert_eq!(file.project_executables, Some(false));
}

#[test]
fn load_config_reads_an_explicit_path() {
    let home = tempfile::tempdir().expect("home");
    let workspace = tempfile::tempdir().expect("workspace");
    let explicit = home.path().join("explicit.toml");
    std::fs::write(&explicit, "default_model = \"claude/explicit-model\"\n").expect("config");
    let (loaded_path, file) = load_config(
        text(&explicit),
        true,
        text(workspace.path()),
        text(home.path()),
    )
    .expect("explicit config");
    assert_eq!(loaded_path, text(&explicit));
    assert_eq!(file.default_model, "claude/explicit-model");
}

// ---- open_schedule and open_workflow ----

#[test]
fn open_schedule_opens_the_schedule_database_under_home() {
    let home = tempfile::tempdir().expect("home");
    let storage = crate::storage::Storage::default();
    let mut stderr = Vec::new();
    let store = open_schedule(&storage, text(home.path()), &mut stderr);
    assert!(store.is_some());
    assert!(home.path().join(".otto/schedule.db").is_file());
    assert!(stderr.is_empty(), "{}", String::from_utf8_lossy(&stderr));
}

#[test]
fn open_schedule_without_a_database_directory_warns_and_continues() {
    let home = tempfile::tempdir().expect("home");
    std::fs::write(home.path().join(".otto"), "not a directory").expect("blocking file");
    let storage = crate::storage::Storage::default();
    let mut stderr = Vec::new();
    assert!(open_schedule(&storage, text(home.path()), &mut stderr).is_none());
    assert_eq!(
        String::from_utf8(stderr).expect("UTF-8"),
        "warning: schedule store unavailable, continuing without scheduled deliveries\n"
    );
}

#[test]
fn open_workflow_opens_the_workflow_database_under_home() {
    let home = tempfile::tempdir().expect("home");
    let storage = crate::storage::Storage::default();
    let mut stderr = Vec::new();
    let store = open_workflow(&storage, text(home.path()), &mut stderr).expect("workflow store");
    assert!(home.path().join(".otto/workflow-runs.db").is_file());
    assert!(
        store
            .list("/fixture-workspace", 10)
            .expect("list runs")
            .is_empty()
    );
    assert!(stderr.is_empty(), "{}", String::from_utf8_lossy(&stderr));
}

#[test]
fn open_workflow_without_a_database_directory_warns_and_continues() {
    let home = tempfile::tempdir().expect("home");
    std::fs::write(home.path().join(".otto"), "not a directory").expect("blocking file");
    let storage = crate::storage::Storage::default();
    let mut stderr = Vec::new();
    assert!(open_workflow(&storage, text(home.path()), &mut stderr).is_none());
    assert_eq!(
        String::from_utf8(stderr).expect("UTF-8"),
        "warning: workflow store unavailable, continuing without workflows\n"
    );
}

// ---- config_environment ----

#[test]
fn config_environment_holds_every_fixed_and_configured_key() {
    let mut file = File::default();
    file.providers.insert(
        "keyed".into(),
        ProviderEntry {
            api_key_env: "FIXTURE_KEYED_KEY".into(),
            ..ProviderEntry::default()
        },
    );
    file.providers.insert(
        "workspace".into(),
        ProviderEntry {
            workspace_id_env: "FIXTURE_WORKSPACE_ID".into(),
            ..ProviderEntry::default()
        },
    );
    file.plugins.bindings.insert(
        "fixture-plugin".into(),
        otto_config::PluginBindings {
            env: Some([("TOKEN".to_string(), "${FIXTURE_PLUGIN_VAR}".to_string())].into()),
            ..Default::default()
        },
    );
    let process = lookup(&[
        ("HOME", "/fixture/home"),
        ("FIXTURE_KEYED_KEY", "keyed-value"),
        ("FIXTURE_WORKSPACE_ID", "workspace-value"),
        ("FIXTURE_PLUGIN_VAR", "plugin-value"),
        ("PATH", "/usr/bin"),
        ("UNRELATED", "not copied"),
    ]);
    let expected = lookup(&[
        ("HOME", "/fixture/home"),
        ("OTTO_PROVIDER", ""),
        ("OTTO_MODEL", ""),
        ("OTTO_API_KEY", ""),
        ("OTTO_UI", ""),
        ("OTTO_TRACE", ""),
        ("GOOGLE_API_KEY", ""),
        ("GOOGLE_SEARCH_ENGINE_ID", ""),
        ("BRAVE_API_KEY", ""),
        ("ANTHROPIC_API_KEY", ""),
        ("FIXTURE_KEYED_KEY", "keyed-value"),
        ("FIXTURE_WORKSPACE_ID", "workspace-value"),
        ("FIXTURE_PLUGIN_VAR", "plugin-value"),
        ("PATH", "/usr/bin"),
        ("TMPDIR", ""),
        ("LANG", ""),
        ("TERM", ""),
    ]);
    assert_eq!(config_environment(&file, &process), expected);
}
