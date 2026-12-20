import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

const SCRIPT = fileURLToPath(new URL('./mutants-diff.sh', import.meta.url));

// A fake `cargo` that answers `cargo mutants --version`, records the arguments of
// every other call and writes the outcome files named by $FAKE_OUTCOMES into the
// `-o` directory, so these tests need neither cargo-mutants nor a Rust build.
const FAKE_CARGO = `#!/bin/sh
[ "$1" = mutants ] || exit 99
shift
if [ "$1" = --version ]; then echo "cargo-mutants \${FAKE_VERSION:-27.1.0}"; exit 0; fi
printf '%s\\n' "$*" >> "$FAKE_CALLS"
printf 'jobs=%s threads=%s\\n' "$CARGO_BUILD_JOBS" "$RUST_TEST_THREADS" >> "$FAKE_CALLS"
while [ $# -gt 0 ]; do
  if [ "$1" = -o ]; then dir=$2/mutants.out; fi
  shift
done
mkdir -p "$dir"
for kind in caught missed timeout unviable; do
  file=$FAKE_OUTCOMES/$kind.txt
  if [ -f "$file" ]; then cp "$file" "$dir/$kind.txt"; fi
done
exit \${FAKE_STATUS:-0}
`;

function git(cwd, ...args) {
  return execFileSync('git', args, { cwd, encoding: 'utf8', env: { ...process.env, GIT_CONFIG_GLOBAL: '/dev/null' } });
}

function write(path, text) {
  mkdirSync(join(path, '..'), { recursive: true });
  writeFileSync(path, text);
}

// A repository with two crates on `main` and a branch that changes `alpha`
// (and, when asked, the nested crate `group/beta`).
function context(t, { changeBeta = false, alphaName = 'otto-alpha' } = {}) {
  // The real path: `git rev-parse --show-toplevel` resolves symbolic links such as /tmp.
  const dir = realpathSync(mkdtempSync(join(tmpdir(), 'otto-mutants-diff-')));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const repo = join(dir, 'repo');
  write(join(repo, 'crates/alpha/Cargo.toml'), `[package]\nname = "${alphaName}"\nversion = "0.1.0"\n`);
  write(join(repo, 'crates/alpha/src/lib.rs'), 'pub fn one() -> u32 {\n    1\n}\n');
  write(join(repo, 'crates/group/beta/Cargo.toml'), '[package]\nname = "otto-beta"\n');
  write(join(repo, 'crates/group/beta/src/lib.rs'), 'pub fn two() -> u32 {\n    2\n}\n');
  write(join(repo, 'README.md'), 'readme\n');
  git(repo, 'init', '-q', '-b', 'main');
  git(repo, '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'add', '.');
  git(repo, '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '-qm', 'base');
  git(repo, 'switch', '-qc', 'feature');
  write(join(repo, 'crates/alpha/src/lib.rs'), 'pub fn one() -> u32 {\n    1 + 0\n}\n');
  write(join(repo, 'README.md'), 'readme changed\n');
  if (changeBeta) write(join(repo, 'crates/group/beta/src/lib.rs'), 'pub fn two() -> u32 {\n    2 * 1\n}\n');
  git(repo, '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '-qam', 'change');

  const bin = join(dir, 'bin');
  write(join(bin, 'cargo'), FAKE_CARGO);
  chmodSync(join(bin, 'cargo'), 0o755);
  const outcomes = join(dir, 'outcomes');
  mkdirSync(outcomes);
  const calls = join(dir, 'calls.txt');
  const run = (env = {}) =>
    spawnSync('sh', [SCRIPT], {
      cwd: repo,
      encoding: 'utf8',
      env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, FAKE_CALLS: calls, FAKE_OUTCOMES: outcomes, ...env },
    });
  const readCalls = () => readFileSync(calls, 'utf8').trim().split('\n');
  return { repo, outcomes, run, readCalls };
}

test('runs one package per changed crate on the branch diff and lists the missed mutants', (t) => {
  const ctx = context(t);
  writeFileSync(join(ctx.outcomes, 'caught.txt'), 'crates/alpha/src/lib.rs:2:5: replace one -> u32 with 0\n');
  writeFileSync(
    join(ctx.outcomes, 'missed.txt'),
    'crates/alpha/src/lib.rs:2:7: replace + with - in one\ncrates/alpha/src/lib.rs:2:7: replace + with * in one\n',
  );
  const result = ctx.run({ FAKE_STATUS: '2' });

  assert.equal(result.status, 0, result.stderr);
  const out = join(ctx.repo, 'target/mutants-diff');
  assert.deepEqual(ctx.readCalls(), [
    `--in-diff ${out}/changes.diff -p otto-alpha --all-features -j 2 -o ${out}/otto-alpha`,
    'jobs=2 threads=8',
  ]);
  const diff = readFileSync(join(out, 'changes.diff'), 'utf8');
  assert.match(diff, /^\+\s+1 \+ 0$/m);
  assert.doesNotMatch(diff, /README/);
  assert.equal(
    result.stdout,
    [
      '## Mutation check (changed lines only)',
      '',
      'cargo-mutants on the lines changed since `main`. Missed mutants are for the reviewer to judge:',
      'a missing test, or a change with no observable effect.',
      '',
      '### otto-alpha',
      '',
      '3 mutants: 1 caught, 0 timeout, 0 unviable, 2 missed',
      '',
      '- crates/alpha/src/lib.rs:2:7: replace + with - in one',
      '- crates/alpha/src/lib.rs:2:7: replace + with * in one',
      '',
      '',
    ].join('\n'),
  );
  assert.equal(readFileSync(join(out, 'report.md'), 'utf8'), result.stdout);
});

test('a nested crate is named from its own Cargo.toml', (t) => {
  const ctx = context(t, { changeBeta: true });
  const result = ctx.run();

  assert.equal(result.status, 0, result.stderr);
  const packages = ctx.readCalls().filter((line) => line.startsWith('--in-diff')).map((line) => line.split(' ')[3]);
  assert.deepEqual(packages, ['otto-alpha', 'otto-beta']);
  assert.match(result.stdout, /### otto-beta\n\n0 mutants: 0 caught, 0 timeout, 0 unviable, 0 missed\n/);
});

test('otto-controller skips its slow plugin tests and the report says so', (t) => {
  const ctx = context(t, { alphaName: 'otto-controller' });
  const result = ctx.run();

  assert.equal(result.status, 0, result.stderr);
  assert.match(ctx.readCalls()[0], / -o \S+\/otto-controller -- --skip markdown_memory_plugin$/);
  assert.match(result.stdout, /0 mutants: .*\n\(tests matching `markdown_memory_plugin` were skipped\)\n/);
});

test('a failed cargo-mutants run is reported and the exit status stays 0', (t) => {
  const ctx = context(t);
  const result = ctx.run({ FAKE_STATUS: '4' });

  assert.equal(result.status, 0);
  const log = join(ctx.repo, 'target/mutants-diff/otto-alpha.log');
  assert.match(result.stdout, new RegExp(`cargo-mutants exited with status 4; see ${log}\n`));
});

test('a branch without Rust changes under crates/ runs no mutants', (t) => {
  const ctx = context(t);
  const result = ctx.run({ MUTANTS_BASE: 'feature' });

  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /No Rust source under crates\/ changed since `feature`\.\n$/);
  assert.throws(() => ctx.readCalls(), { code: 'ENOENT' });
});

test('a missing cargo-mutants prints the install command and exits 1', (t) => {
  const ctx = context(t);
  const result = ctx.run({ PATH: `${join(ctx.repo, 'no-bin')}:/usr/bin:/bin` });

  assert.equal(result.status, 1);
  assert.match(result.stderr, /cargo install --locked cargo-mutants --version 27\.1\.0/);
  assert.equal(result.stdout, '');
});

test('another cargo-mutants version gives a warning and still runs', (t) => {
  const ctx = context(t);
  const result = ctx.run({ FAKE_VERSION: '26.0.0' });

  assert.equal(result.status, 0);
  assert.match(result.stderr, /warning: expected cargo-mutants 27\.1\.0, found: cargo-mutants 26\.0\.0/);
  assert.equal(ctx.readCalls().length, 2);
});
