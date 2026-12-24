#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
[[ $(uname -s) == Linux ]] || { echo 'Run this preview inside Linux.' >&2; exit 1; }
cargo build --release --locked
export OTTER_HOME="${OTTER_HOME:-$(mktemp -d "${TMPDIR:-/tmp}/otter-linux-preview.XXXXXX")}"
printf 'Preview library: %s\n' "$OTTER_HOME"
exec "${CARGO_TARGET_DIR:-target}/release/otter"
