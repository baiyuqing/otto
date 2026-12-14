#!/bin/sh
# Usage: plugins/markdown-memory/install.sh
set -eu
cd "$(dirname "$0")"
command -v bun >/dev/null || { echo "bun is required: https://bun.sh" >&2; exit 1; }
bun build src/main.ts --compile --outfile bin/memory
# trust is bound to the package digest; a rebuilt package must be removed and installed again
otto plugin remove markdown-memory 2>/dev/null || true
otto plugin install .
otto plugin inspect markdown-memory
otto plugin trust markdown-memory
echo "Add [memory] backend = \"plugin:markdown-memory\" to ~/.config/otto/config.toml, then start a new session"
