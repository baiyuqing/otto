#!/usr/bin/env node
// Local gate behind `make check-fast`: runs only the checks that cover the
// paths changed since the merge base with origin/main (committed, staged,
// unstaged and untracked). `make check-fast` holds a lock shared by all
// worktrees, so one runs at a time. See "Local verification" in docs/development.md.
import { execFileSync, spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const ROOT_RUST = ['Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml'];
// Crate manifests, build scripts and crate roots affect every test target of the crate.
// Crate directories are `crates/<crate>`; `CRATE_DIRS` also accepts deeper levels.
const CRATE_DIRS = String.raw`(?:[^/]+/)+`;
const CRATE_ENTRY = new RegExp(String.raw`^crates/${CRATE_DIRS}(?:Cargo\.toml|build\.rs|src/lib\.rs|src/main\.rs)$`);
const FIXTURES = /^crates\/(?:assembly|controller)\/src\/fixtures(?:\/|\.rs$)/;
const CORE_CRATE = /^crates\/core\//;
const SESSION_CRATE = /^crates\/session\//;
// Lib crates whose `src/<module>` paths map to a `--lib -- <module>::` filter;
// their lib tests share one `cargo test --workspace --lib` invocation.
// `http-client` is not listed: its tests sit in one `tests` module, so a module
// filter would miss them, and any change there selects the full test run.
const LIB_CRATES = [
  'assembly', 'controller', 'config-store', 'deadline', 'approval', 'tool', 'file-tools', 'shell-tool', 'web-tools', 'session-tools', 'model-tools', 'mcp', 'skill', 'memory', 'plugin',
  'delivery', 'schedule', 'subagent',
  'fs', 'process', 'random', 'workspace', 'redact', 'model-catalog', 'turn-limits', 'transcript', 'context-estimate', 'compaction', 'events', 'transcript-view', 'sandbox', 'auth', 'provider',
  'http-transport', 'log', 'herdr', 'storage', 'usage', 'faults',
  'session', 'http-server', 'acp', 'tui', 'cli',
];
const MODULE_PATH = new RegExp(`^crates/(?:${LIB_CRATES.join('|')})/src/([^/.]+)(?:/|\\.rs$)`);
const TEST_PATH = new RegExp(`^crates/(?:${LIB_CRATES.join('|')})/tests/([^/]+)\\.rs$`);
const LICENSE_INPUTS = /^(Cargo\.toml|Cargo\.lock|crates\/(?:[^/]+\/)+Cargo\.toml|scripts\/license-check\.mjs)$/;
const KEYCHAIN_ACCEPTANCE = /^(?:native\/macos\/keychain-acceptance\/|scripts\/keychain-acceptance\/)/;
const SELECTOR_INPUTS = new Set(['Makefile', 'scripts/check-changed.mjs', 'scripts/check-changed.test.mjs']);

// plan maps repo-relative POSIX paths to the ordered commands that check them
// and the sorted list of paths no rule covers.
export function plan(paths) {
  const has = (f) => paths.some(f);
  const unchecked = [];
  const modules = new Set();
  const tests = new Set();
  let full = false;
  for (const p of paths) {
    const inRust = p.startsWith('crates/') || p.startsWith('testdata/');
    const known =
      inRust || ROOT_RUST.includes(p) || /^(connect|scripts|docs)\//.test(p) || KEYCHAIN_ACCEPTANCE.test(p) ||
      SELECTOR_INPUTS.has(p) || p === 'LICENSE' || p.endsWith('.md');
    if (!known) unchecked.push(p);
    if (ROOT_RUST.includes(p) || p.startsWith('testdata/') || CORE_CRATE.test(p) || CRATE_ENTRY.test(p)) full = true;
    else if (FIXTURES.test(p)) full = true; // `otto_assembly::fixtures` and `otto_controller::fixtures` back tests in every crate
    else if (inRust) {
      const mod = p.match(MODULE_PATH);
      const test = p.match(TEST_PATH);
      if (mod) modules.add(mod[1]);
      else if (test) tests.add(test[1]);
      else full = true; // conservative: any other crates/ path
    }
  }
  const under = (d) => has((p) => p.startsWith(d));
  const rustPath = has((p) => p.startsWith('crates/') || p.startsWith('testdata/') || ROOT_RUST.includes(p));
  const selectorInput = has((p) => SELECTOR_INPUTS.has(p));
  const encryptedSessions = full || selectorInput || has((p) => SESSION_CRATE.test(p));
  const keychainAcceptance = selectorInput || has((p) => KEYCHAIN_ACCEPTANCE.test(p));
  const steps = [];
  if (has((p) => p.endsWith('.rs'))) steps.push('cargo fmt --all -- --check');
  if (rustPath) steps.push('cargo clippy --workspace --all-targets -- -D warnings');
  if (encryptedSessions) steps.push('make lint-encrypted-sessions');
  if (full) steps.push('cargo test --workspace');
  else {
    // --workspace, not -p <crate>: -p unifies features differently and rebuilds dependencies.
    // `--lib -- <module>::` filters the lib tests of every crate; `--test <name>` selects the
    // target in whichever crate owns it.
    if (modules.size) steps.push(`cargo test --workspace --lib -- ${[...modules].sort().map((m) => `${m}::`).join(' ')}`);
    if (tests.size) steps.push(`cargo test --workspace ${[...tests].sort().map((t) => `--test ${t}`).join(' ')}`);
  }
  if (encryptedSessions) steps.push('make test-encrypted-sessions');
  if (under('chat-connector/')) steps.push('make connect-check');
  if (under('scripts/') || selectorInput) steps.push('make scripts-test');
  if (keychainAcceptance) steps.push('make test-keychain-acceptance');
  if (has((p) => LICENSE_INPUTS.test(p))) steps.push('make license-check');
  return { steps, unchecked: unchecked.sort() };
}

function main() {
  const root = fileURLToPath(new URL('..', import.meta.url));
  const git = (...args) => execFileSync('git', args, { cwd: root, encoding: 'utf8' }).trim();
  let base;
  for (const ref of ['origin/main', 'main']) {
    try {
      base = git('merge-base', 'HEAD', ref);
      break;
    } catch {}
  }
  if (!base) {
    console.error('check-fast: no merge base with origin/main or main');
    process.exit(1);
  }
  const short = base.slice(0, 9);
  const files = [...new Set([...git('diff', '--name-only', base).split('\n'), ...git('ls-files', '--others', '--exclude-standard').split('\n')].filter(Boolean))];
  if (!files.length) {
    console.log(`check-fast: no changes since ${short}`);
    return;
  }
  const { steps, unchecked } = plan(files);
  console.log(`check-fast: ${files.length} changed paths since ${short}`);
  for (const s of steps) console.log(`  run: ${s}`);
  if (unchecked.length) console.log(`check-fast: not checked here (make check runs the full gate): ${unchecked.join(' ')}`);
  for (const s of [...steps, 'node scripts/code-limits.mjs', `git diff --check ${base}`]) {
    const r = spawnSync(s, { cwd: root, shell: true, stdio: 'inherit' });
    if (r.status !== 0) {
      console.error(`check-fast: failed: ${s}`);
      process.exit(r.status ?? 1);
    }
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) main();
