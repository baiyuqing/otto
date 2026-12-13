import assert from 'node:assert/strict';
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { delimiter, join } from 'node:path';
import { tmpdir } from 'node:os';
import { execFileSync } from 'node:child_process';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { plan } from './check-changed.mjs';

const FMT = 'cargo fmt --all -- --check';
const CLIPPY = 'cargo clippy --workspace --all-targets -- -D warnings';
const FULL = 'cargo test --workspace';
const LICENSE = 'make license-check';
const ENCRYPTED_LINT = 'make lint-encrypted-sessions';
const ENCRYPTED_TEST = 'make test-encrypted-sessions';
const ACCEPTANCE = 'make test-keychain-acceptance';

test('check-fast runs the selector directly without a worktree lock utility', () => {
  const fixture = mkdtempSync(join(tmpdir(), 'otto-check-fast-'));
  const bin = join(fixture, 'bin');
  const scripts = join(fixture, 'scripts');
  const calls = join(fixture, 'selector-calls');
  mkdirSync(bin);
  mkdirSync(scripts);
  writeFileSync(join(scripts, 'check-changed.mjs'), `
    import { appendFileSync } from 'node:fs';
    appendFileSync(process.env.SELECTOR_CALLS, 'called\\n');
    console.log('selector fixture ran');
  `);
  for (const utility of ['lockf', 'flock']) {
    const stub = join(bin, utility);
    writeFileSync(stub, '#!/bin/sh\nexit 87\n');
    chmodSync(stub, 0o755);
  }

  try {
    const makefile = fileURLToPath(new URL('../Makefile', import.meta.url));
    const output = execFileSync('make', ['-f', makefile, 'check-fast'], {
      cwd: fixture,
      encoding: 'utf8',
      env: {
        ...process.env,
        PATH: `${bin}${delimiter}${process.env.PATH}`,
        SELECTOR_CALLS: calls,
      },
    });
    assert.match(output, /selector fixture ran/);
    assert.equal(readFileSync(calls, 'utf8'), 'called\n');
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
});

test('two modules share one --lib step, no full test', () => {
  const { steps, unchecked } = plan(['crates/assembly/src/memory/store.rs', 'crates/controller/src/management.rs', 'crates/assembly/src/memory/x.rs']);
  assert.deepEqual(steps, [FMT, CLIPPY, 'cargo test --workspace --lib -- management:: memory::']);
  assert.deepEqual(unchecked, []);
});

test('otto-core change selects full tests, not --lib', () => {
  const { steps } = plan(['crates/core/src/lib.rs', 'crates/assembly/src/memory/store.rs']);
  assert.deepEqual(steps, [FMT, CLIPPY, ENCRYPTED_LINT, FULL, ENCRYPTED_TEST]);
});

test('top-level integration test files map to --test', () => {
  const { steps } = plan(['crates/controller/tests/b.rs', 'crates/cli/tests/a.rs']);
  assert.deepEqual(steps, [FMT, CLIPPY, 'cargo test --workspace --test a --test b']);
});

test('modules of the frontend crates map to --lib filters by module name', () => {
  const { steps } = plan(['crates/http-server/src/turn_routes.rs', 'crates/acp/src/stdio/x.rs', 'crates/cli/src/run/attach.rs']);
  assert.deepEqual(steps, [FMT, CLIPPY, 'cargo test --workspace --lib -- run:: stdio:: turn_routes::']);
});

test('modules of otto-tui map to --lib filters and otto-http-client selects full tests', () => {
  const { steps } = plan(['crates/tui/src/tui/app.rs', 'crates/tui/src/repl/repl.rs']);
  assert.deepEqual(steps, [FMT, CLIPPY, 'cargo test --workspace --lib -- repl:: tui::']);
  assert.ok(plan(['crates/http-client/src/sessions.rs']).steps.includes(FULL));
});

test('modules of otto-fs, otto-log and otto-http-transport map to --lib filters by module name', () => {
  const { steps } = plan(['crates/fs/src/posix.rs', 'crates/log/src/diagnostics.rs', 'crates/http-transport/src/sse.rs']);
  assert.deepEqual(steps, [FMT, CLIPPY, 'cargo test --workspace --lib -- diagnostics:: posix:: sse::']);
});

test('modules of otto-storage map to --lib filters by module name', () => {
  const { steps } = plan(['crates/storage/src/worker.rs', 'crates/storage/src/drivers/sqlite.rs']);
  assert.deepEqual(steps, [FMT, CLIPPY, 'cargo test --workspace --lib -- drivers:: worker::']);
});

test('modules of otto-faults map to --lib filters by module name', () => {
  const { steps } = plan(['crates/faults/src/plan.rs', 'crates/faults/src/publish.rs']);
  assert.deepEqual(steps, [FMT, CLIPPY, 'cargo test --workspace --lib -- plan:: publish::']);
});

test('otto-session modules run focused feature checks without native acceptance', () => {
  const { steps, unchecked } = plan(['crates/session/src/lease/keeper.rs', 'crates/session/src/list.rs']);
  assert.deepEqual(steps, [FMT, CLIPPY, ENCRYPTED_LINT, 'cargo test --workspace --lib -- lease:: list::',
    ENCRYPTED_TEST]);
  assert.deepEqual(unchecked, []);
});

test('module and integration test steps run in that order', () => {
  const { steps } = plan(['crates/assembly/tests/a.rs', 'crates/assembly/src/skill/mod.rs']);
  assert.deepEqual(steps.slice(2), ['cargo test --workspace --lib -- skill::', 'cargo test --workspace --test a']);
});

test('test support directories and crate entry files select full tests', () => {
  for (const p of [
    'crates/assembly/tests/binary_harness/mod.rs',
    'crates/assembly/tests/fixtures/x.json',
    'crates/cli/tests/acp_attach/commands.rs',
    'crates/assembly/src/fixtures.rs',
    'crates/assembly/src/fixtures/scripted_provider.rs',
    'crates/controller/src/fixtures.rs',
    'crates/controller/src/fixtures/runtime_session.rs',
    'crates/assembly/src/lib.rs',
    'crates/assembly/build.rs',
    'crates/assembly/Cargo.toml',
    'crates/controller/src/lib.rs',
    'crates/controller/Cargo.toml',
    'crates/http-server/src/lib.rs',
    'crates/acp/Cargo.toml',
    'crates/cli/src/main.rs',
    'testdata/x.json',
    'crates/other/src/a.rs',
  ]) {
    assert.ok(plan([p]).steps.includes(FULL), p);
  }
  assert.ok(!plan(['testdata/x.json']).steps.includes(FMT));
});

test('root Cargo files select clippy and full tests, plus gates for optional code, no fmt', () => {
  assert.deepEqual(plan(['Cargo.lock']).steps, [CLIPPY, ENCRYPTED_LINT, FULL, ENCRYPTED_TEST, LICENSE]);
});

test('documentation needs no step and is not unchecked', () => {
  assert.deepEqual(plan(['docs/x.md', 'README.md', 'LICENSE']), { steps: [], unchecked: [] });
});

test('CI config and unknown directories are unchecked, sorted', () => {
  assert.deepEqual(plan(['desktop/a', '.github/workflows/checks.yml']), {
    steps: [],
    unchecked: ['.github/workflows/checks.yml', 'desktop/a'],
  });
});

test('markdown fixture under crates follows the module rule', () => {
  assert.deepEqual(plan(['crates/assembly/src/skill/x/SKILL.md']).steps, [CLIPPY, 'cargo test --workspace --lib -- skill::']);
});

test('connect and scripts paths', () => {
  assert.deepEqual(plan(['chat-connector/main.go']).steps, ['make connect-check']);
  assert.deepEqual(plan(['scripts/a.mjs']).steps, ['make scripts-test']);
});

test('selector and Makefile changes run their own tests and acceptance gate', () => {
  for (const path of ['Makefile', 'scripts/check-changed.mjs', 'scripts/check-changed.test.mjs']) {
    assert.deepEqual(plan([path]), {
      steps: [ENCRYPTED_LINT, ENCRYPTED_TEST, 'make scripts-test', ACCEPTANCE], unchecked: [],
    }, path);
  }
});

test('only acceptance directory inputs select the native acceptance gate', () => {
  assert.deepEqual(plan(['native/macos/keychain-acceptance/KeyStore.swift']), {
    steps: [ACCEPTANCE], unchecked: [],
  });
  assert.deepEqual(plan(['scripts/keychain-acceptance/test_profile_verifier.py']), {
    steps: ['make scripts-test', ACCEPTANCE], unchecked: [],
  });
  assert.deepEqual(plan(['scripts/keychain-acceptance/test_build.py']), {
    steps: ['make scripts-test', ACCEPTANCE], unchecked: [],
  });

  for (const path of [
    'native/macos/keychain-acceptance-notes/KeyStore.swift',
    'native/ios/keychain-acceptance/KeyStore.swift',
    'scripts/keychain-acceptance-notes/test_build.py',
    'scripts/other/test_build.py',
  ]) {
    assert.ok(!plan([path]).steps.includes(ACCEPTANCE), path);
  }
});

test('broad workspace and otto-session paths retain feature gates without native acceptance', () => {
  for (const path of ['Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml', 'testdata/x.json',
    'crates/core/src/x.rs', 'crates/assembly/src/fixtures.rs', 'crates/controller/src/fixtures.rs', 'crates/cli/src/main.rs',
    'crates/session/Cargo.toml']) {
    const { steps, unchecked } = plan([path]);
    assert.ok(steps.includes(FULL), path);
    for (const step of [ENCRYPTED_LINT, ENCRYPTED_TEST]) {
      assert.equal(steps.filter((s) => s === step).length, 1, `${path}: ${step}`);
    }
    assert.ok(!steps.includes(ACCEPTANCE), path);
    assert.deepEqual(unchecked, [], path);
  }
});

test('license check runs for manifests and lock files only', () => {
  for (const p of ['Cargo.lock', 'Cargo.toml', 'crates/assembly/Cargo.toml', 'scripts/license-check.mjs']) {
    assert.ok(plan([p]).steps.includes(LICENSE), p);
  }
  for (const p of ['crates/assembly/src/tool/x.rs', 'scripts/a.mjs']) assert.ok(!plan([p]).steps.includes(LICENSE), p);
});

test('mixed change keeps the documented order and acceptance follows only its inputs', () => {
  const { steps } = plan(['scripts/a.mjs', 'chat-connector/a.go', 'crates/cli/src/a.rs']);
  assert.deepEqual(steps, [FMT, CLIPPY, 'cargo test --workspace --lib -- a::', 'make connect-check', 'make scripts-test']);

  const accepted = plan(['crates/core/src/lib.rs', 'scripts/keychain-acceptance/test_build.py']);
  assert.deepEqual(accepted.steps, [FMT, CLIPPY, ENCRYPTED_LINT, FULL, ENCRYPTED_TEST,
    'make scripts-test', ACCEPTANCE]);
});

test('every tests/*.rs file of the lib crates maps to --test <name>', () => {
  const root = fileURLToPath(new URL('..', import.meta.url));
  // Crate directories come from the workspace members.
  const members = [...readFileSync(join(root, 'Cargo.toml'), 'utf8').match(/members\s*=\s*\[([^\]]*)\]/)[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]);
  let seen = 0;
  for (const crate of [
    'assembly', 'controller', 'config-store', 'deadline', 'approval', 'tool', 'file-tools', 'shell-tool', 'web-tools', 'session-tools', 'model-tools', 'mcp', 'skill', 'memory', 'plugin',
    'delivery', 'schedule', 'subagent',
    'fs', 'process', 'random', 'workspace', 'sandbox', 'provider', 'context-estimate', 'compaction',
    'http-transport', 'log', 'herdr', 'storage', 'usage', 'faults',
    'session', 'http-server', 'acp', 'cli',
  ]) {
    const member = members.find((m) => m.split('/').at(-1) === crate);
    if (!member) continue;
    const dir = join(root, member, 'tests');
    let names;
    try {
      names = readdirSync(dir).filter((f) => f.endsWith('.rs'));
    } catch {
      continue;
    }
    for (const f of names) {
      seen += 1;
      const { steps } = plan([`${member}/tests/${f}`]);
      assert.ok(steps.includes(`cargo test --workspace --test ${f.slice(0, -3)}`), `${crate}/${f}`);
    }
  }
  assert.ok(seen > 0);
});
