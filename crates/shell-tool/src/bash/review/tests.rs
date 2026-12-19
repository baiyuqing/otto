//! Tests for the review facts, the git review target and the first-push diff
//! in `bash/review.rs`.

use super::*;
use serde_json::Value;

/// Executor that answers `git` invocations from a fixed table.
///
/// `run_git` prefixes every call with `git -c core.fsmonitor=false`. The
/// remaining arguments, joined with single spaces, select the stdout reply.
/// An unlisted invocation exits with status 1 and no output.
struct GitReplies {
    replies: Vec<(String, String)>,
    calls: Mutex<Vec<String>>,
}

impl GitReplies {
    fn new(replies: &[(&str, &str)]) -> Self {
        Self {
            replies: replies
                .iter()
                .map(|(args, stdout)| ((*args).to_owned(), (*stdout).to_owned()))
                .collect(),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl CommandExecutor for GitReplies {
    async fn execute(
        &self,
        request: Request,
        streams: Streams<'_>,
        _cancel: &CancellationToken,
    ) -> (ExitStatus, Result<(), Error>) {
        assert_eq!(request.argv[..3], ["git", "-c", "core.fsmonitor=false"]);
        let args = request.argv[3..].join(" ");
        self.calls.lock().unwrap().push(args.clone());
        match self.replies.iter().find(|(known, _)| *known == args) {
            Some((_, stdout)) => {
                streams.stdout.write_all(stdout.as_bytes()).unwrap();
                (ExitStatus::default(), Ok(()))
            }
            None => (
                ExitStatus {
                    code: 1,
                    ..ExitStatus::default()
                },
                Ok(()),
            ),
        }
    }
}

fn tool_with(dir: &tempfile::TempDir, executor: Arc<dyn CommandExecutor>) -> BashTool {
    let workspace = Workspace::new(dir.path()).expect("the workspace opens");
    BashTool::new(
        &workspace,
        executor,
        "/bin/sh",
        Vec::new(),
        Duration::from_secs(3),
        1024,
        &[],
    )
    .expect("the fixture configuration is valid")
}

fn tool(dir: &tempfile::TempDir) -> BashTool {
    tool_with(dir, Arc::new(GitReplies::new(&[])))
}

/// The resolved workspace root, as `review_facts` reports `cwd`.
fn root(dir: &tempfile::TempDir) -> PathBuf {
    Workspace::new(dir.path())
        .expect("the workspace opens")
        .root()
        .to_path_buf()
}

/// The fact entry for a regular file that was read in full.
fn read_fact(path: &str, body: &[u8]) -> Value {
    json!({
        "path": path,
        "sha256": hex::encode(sha2::Sha256::digest(body)),
        "body": String::from_utf8(body.to_vec()).unwrap(),
    })
}

fn unavailable_fact(path: &str, optional: bool) -> Value {
    json!({"path": path, "unavailable": true, "optional": optional})
}

#[test]
fn build_recipes_are_bound_only_for_the_command_word() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("Cargo.toml"), "[package]\n").unwrap();
    std::fs::write(dir.path().join("package.json"), "{}\n").unwrap();
    // GNUmakefile is the first name GNU make looks for, so the recipe path
    // is the same on case-sensitive and case-insensitive file systems.
    std::fs::write(dir.path().join("GNUmakefile"), "all:\n").unwrap();
    let tool = tool(&dir);

    let facts = tool.review_facts("cargo build");
    assert_eq!(
        facts["files"],
        json!([
            read_fact("Cargo.toml", b"[package]\n"),
            unavailable_fact("build.rs", true),
        ])
    );
    for command in [
        "npm test",
        "pnpm test",
        "yarn test",
        "bun test",
        "/usr/bin/npm test",
    ] {
        assert_eq!(
            tool.review_facts(command)["files"],
            json!([read_fact("package.json", b"{}\n")]),
            "{command}"
        );
    }
    for command in ["make", "gmake all"] {
        assert_eq!(
            tool.review_facts(command)["files"],
            json!([read_fact("GNUmakefile", b"all:\n")]),
            "{command}"
        );
    }

    // The same names as arguments of another program bind nothing.
    for command in [
        "echo make",
        "echo gmake",
        "echo cargo",
        "echo npm pnpm yarn bun",
        "echo git",
    ] {
        let facts = tool.review_facts(command);
        assert_eq!(facts["files"], json!([]), "{command}");
        assert_eq!(facts["required_facts_truncated"], false, "{command}");
    }
}

#[test]
fn git_command_word_binds_head_and_config() {
    let dir = tempfile::tempdir().unwrap();
    let tool = tool(&dir);
    let facts = tool.review_facts("git status");
    assert_eq!(
        facts["files"],
        json!([
            unavailable_fact(".git/HEAD", false),
            unavailable_fact(".git/config", false),
        ])
    );
}

#[test]
fn required_facts_truncate_after_twelve_paths() {
    let dir = tempfile::tempdir().unwrap();
    let tool = tool(&dir);
    let names: Vec<String> = (1..=13).map(|index| format!("f{index:02}.sh")).collect();

    let twelve = tool.review_facts(&format!("cat {}", names[..12].join(" ")));
    assert_eq!(twelve["required_facts_truncated"], false);
    let expected: Vec<Value> = names[..12]
        .iter()
        .map(|name| unavailable_fact(name, false))
        .collect();
    assert_eq!(twelve["files"], json!(expected));

    let thirteen = tool.review_facts(&format!("cat {}", names.join(" ")));
    assert_eq!(thirteen["required_facts_truncated"], true);
    assert_eq!(thirteen["files"], json!(expected));

    let none = tool.review_facts("true");
    assert_eq!(none["files"], json!([]));
    assert_eq!(none["required_facts_truncated"], false);
}

#[test]
fn each_file_payload_is_limited_to_twelve_kibibytes() {
    let dir = tempfile::tempdir().unwrap();
    let exact = vec![b'a'; 12 * 1024];
    let over = vec![b'b'; 12 * 1024 + 1];
    std::fs::write(dir.path().join("a.sh"), &exact).unwrap();
    std::fs::write(dir.path().join("b.sh"), &over).unwrap();
    let facts = tool(&dir).review_facts("cat a.sh b.sh");
    assert_eq!(
        facts["files"],
        json!([read_fact("a.sh", &exact), unavailable_fact("b.sh", false)])
    );
}

#[test]
fn file_payloads_share_a_twenty_four_kibibyte_budget() {
    let dir = tempfile::tempdir().unwrap();
    let full = vec![b'a'; 12 * 1024];
    std::fs::write(dir.path().join("a.sh"), &full).unwrap();
    std::fs::write(dir.path().join("b.sh"), &full).unwrap();
    std::fs::write(dir.path().join("c.sh"), "").unwrap();
    std::fs::write(dir.path().join("d.sh"), "x").unwrap();
    let facts = tool(&dir).review_facts("cat a.sh b.sh c.sh d.sh");
    // a.sh and b.sh use the whole budget: the empty c.sh still fits, the
    // one-byte d.sh does not.
    assert_eq!(
        facts["files"],
        json!([
            read_fact("a.sh", &full),
            read_fact("b.sh", &full),
            read_fact("c.sh", b""),
            unavailable_fact("d.sh", false),
        ])
    );
}

#[test]
fn static_redirect_target_with_shell_pattern_characters_is_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let tool = tool(&dir);
    for target in [
        "out*.txt",
        "out?.txt",
        "out$x.txt",
        "out`x`.txt",
        "out~.txt",
    ] {
        let facts = tool.review_facts(&format!("echo a > '{target}'"));
        assert_eq!(
            facts["targets"],
            json!([{"path": target, "unavailable": true}]),
            "{target}"
        );
        assert_eq!(facts["target_unavailable"], true, "{target}");
    }
    let facts = tool.review_facts("echo a > out.txt");
    assert_eq!(
        facts["targets"],
        json!([{
            "path": "out.txt",
            "resolved": root(&dir).join("out.txt"),
            "exists": false,
            "regular_file": false,
            "outside_workspace": false,
        }])
    );
    assert_eq!(facts["target_unavailable"], false);
}

#[test]
fn make_directory_options_apply_in_order() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("sub/inner")).unwrap();
    std::fs::write(dir.path().join("sub/inner/GNUmakefile"), "inner:\n").unwrap();
    let facts = tool(&dir).review_facts("make -k -s -C sub -Cinner");
    assert_eq!(facts["cwd"], json!(root(&dir).join("sub/inner")));
    assert_eq!(
        facts["files"],
        json!([read_fact("GNUmakefile", b"inner:\n")])
    );
}

#[test]
fn git_review_target_refuses_git_dir_and_work_tree_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let tool = tool(&dir);
    assert_eq!(
        tool.git_review_target("git push origin feature"),
        Ok(Some(root(&dir)))
    );
    assert_eq!(tool.git_review_target("echo push"), Ok(None));
    for command in [
        "git -c core.hooksPath=x push",
        "git --git-dir=.other push",
        "git --git-dir .other push",
        "git --work-tree=other push",
        "git --work-tree other push",
    ] {
        assert_eq!(tool.git_review_target(command), Err(()), "{command}");
    }
}

const BASE: &str = "1111111111111111111111111111111111111111";
const ANCESTOR: &str = "2222222222222222222222222222222222222222";

fn rev_parse(name: &str) -> String {
    format!("rev-parse --verify refs/remotes/origin/{name}^{{commit}}")
}

async fn first_push(replies: &[(&str, &str)]) -> (Option<(String, Value)>, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let executor = Arc::new(GitReplies::new(replies));
    let tool = tool_with(&dir, executor.clone());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let diff = tool
        .first_push_diff(
            dir.path(),
            "git push -u origin feature",
            deadline,
            &CancellationToken::new(),
        )
        .await;
    (diff, executor.calls())
}

#[tokio::test]
async fn first_push_diff_uses_a_verified_remote_base_and_merge_base() {
    let head = rev_parse("HEAD");
    let merge_base = format!("merge-base {BASE} HEAD");
    let diff = format!("--no-pager diff --no-ext-diff --no-textconv {ANCESTOR} HEAD");
    let base_line = format!("{BASE}\n");
    let ancestor_line = format!("{ANCESTOR}\n");
    let (result, calls) = first_push(&[
        (&head, &base_line),
        (&merge_base, &ancestor_line),
        (&diff, "+feature line\n"),
    ])
    .await;
    assert_eq!(
        result,
        Some((
            "+feature line\n".to_owned(),
            json!({"reference":"refs/remotes/origin/HEAD","commit":BASE,"merge_base":ANCESTOR}),
        ))
    );
    assert_eq!(calls, [head, merge_base, diff]);
}

#[tokio::test]
async fn first_push_diff_skips_a_remote_base_that_is_not_a_full_hex_object_id() {
    let main = format!("{}\n", "3".repeat(64));
    let merge_base = format!("merge-base {} HEAD", "3".repeat(64));
    let diff = format!("--no-pager diff --no-ext-diff --no-textconv {ANCESTOR} HEAD");
    let ancestor_line = format!("{ANCESTOR}\n");
    // Forty characters that are not hex, and hex of length 39.
    for bad in ["z".repeat(40), "1".repeat(39)] {
        let bad_line = format!("{bad}\n");
        let bad_merge_base = format!("merge-base {bad} HEAD");
        let (result, _) = first_push(&[
            (&rev_parse("HEAD"), &bad_line),
            (&bad_merge_base, &ancestor_line),
            (&rev_parse("main"), &main),
            (&merge_base, &ancestor_line),
            (&diff, "+main diff\n"),
        ])
        .await;
        assert_eq!(
            result,
            Some((
                "+main diff\n".to_owned(),
                json!({"reference":"refs/remotes/origin/main","commit":"3".repeat(64),"merge_base":ANCESTOR}),
            )),
            "{bad}"
        );
    }
}

#[tokio::test]
async fn first_push_diff_skips_a_merge_base_that_is_not_a_full_hex_object_id() {
    let merge_base = format!("merge-base {BASE} HEAD");
    let base_line = format!("{BASE}\n");
    for bad in ["g".repeat(40), "2".repeat(41)] {
        let bad_line = format!("{bad}\n");
        let bad_diff = format!("--no-pager diff --no-ext-diff --no-textconv {bad} HEAD");
        let (result, calls) = first_push(&[
            (&rev_parse("HEAD"), &base_line),
            (&rev_parse("main"), &base_line),
            (&rev_parse("master"), &base_line),
            (&merge_base, &bad_line),
            (&bad_diff, "+unverified\n"),
        ])
        .await;
        assert_eq!(result, None, "{bad}");
        // Every candidate base was tried and no diff ran.
        assert_eq!(
            calls,
            [
                rev_parse("HEAD"),
                merge_base.clone(),
                rev_parse("main"),
                merge_base.clone(),
                rev_parse("master"),
                merge_base.clone(),
            ],
            "{bad}"
        );
    }
}
