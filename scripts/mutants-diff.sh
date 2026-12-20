#!/bin/sh
# `make mutants-diff`: runs cargo-mutants on the Rust lines this branch changed
# since its merge base with $MUTANTS_BASE (default `main`) and prints a Markdown
# report for the PR body. The report is for a reviewer to judge; the exit status
# is 0 whatever the mutants' outcomes. See "Mutation check" in
# docs/development/workflow.md.
set -eu

base=${MUTANTS_BASE:-main}
want_version=27.1.0
root=$(git rev-parse --show-toplevel)
cd "$root"
out=${MUTANTS_OUT:-$root/target/mutants-diff}

if ! version=$(cargo mutants --version 2>/dev/null); then
  echo "cargo-mutants is not installed. Install it with:" >&2
  echo "  cargo install --locked cargo-mutants --version $want_version" >&2
  exit 1
fi
case $version in
  *"$want_version"*) ;;
  *) echo "warning: expected cargo-mutants $want_version, found: $version" >&2 ;;
esac

# Tests skipped per package, because each takes tens of seconds and would run
# once per mutant. The report names them; mutants only they catch show as missed.
skipped_tests() {
  case $1 in
    otto-controller) echo markdown_memory_plugin ;;
    *) ;;
  esac
}

# The package that owns a file: the `name` of the nearest Cargo.toml above it.
package_of() {
  dir=$(dirname "$1")
  while [ "$dir" != . ] && [ "$dir" != / ]; do
    if [ -f "$dir/Cargo.toml" ]; then
      sed -n 's/^name *= *"\([^"]*\)".*/\1/p' "$dir/Cargo.toml" | head -n 1
      return
    fi
    dir=$(dirname "$dir")
  done
}

count() {
  if [ -f "$1" ]; then grep -c . "$1" || true; else echo 0; fi
}

rm -rf "$out"
mkdir -p "$out"
diff_file=$out/changes.diff
git diff "$base"...HEAD -- 'crates/*.rs' > "$diff_file"

packages=$(git diff --name-only "$base"...HEAD -- 'crates/*.rs' | while read -r file; do
  [ -f "$file" ] && package_of "$file"
done | sort -u)

report=$out/report.md
{
  echo "## Mutation check (changed lines only)"
  echo
  echo "cargo-mutants on the lines changed since \`$base\`. Missed mutants are for the reviewer to judge:"
  echo "a missing test, or a change with no observable effect."
  echo
} > "$report"

if [ -z "$packages" ]; then
  echo "No Rust source under crates/ changed since \`$base\`." >> "$report"
fi

for package in $packages; do
  skip=$(skipped_tests "$package")
  echo "mutants-diff: $package" >&2
  set -- --in-diff "$diff_file" -p "$package" --all-features -j 2 -o "$out/$package"
  if [ -n "$skip" ]; then set -- "$@" -- --skip "$skip"; fi
  status=0
  CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=8 nice -n 10 cargo mutants "$@" > "$out/$package.log" 2>&1 || status=$?
  result=$out/$package/mutants.out
  missed=$(count "$result/missed.txt")
  caught=$(count "$result/caught.txt")
  timeout=$(count "$result/timeout.txt")
  unviable=$(count "$result/unviable.txt")
  total=$((missed + caught + timeout + unviable))
  {
    echo "### $package"
    echo
    echo "$total mutants: $caught caught, $timeout timeout, $unviable unviable, $missed missed"
    if [ -n "$skip" ]; then echo "(tests matching \`$skip\` were skipped)"; fi
    # cargo-mutants exits 0 when all are caught, 2 with missed and 3 with timeouts;
    # any other status means the run itself failed (for example the unmutated tests).
    case $status in
      0 | 2 | 3) ;;
      *) echo "cargo-mutants exited with status $status; see $out/$package.log" ;;
    esac
    if [ "$missed" -gt 0 ]; then
      echo
      sed 's/^/- /' "$result/missed.txt"
    fi
    echo
  } >> "$report"
done

cat "$report"
echo "mutants-diff: report written to $report" >&2
