#!/usr/bin/env bash
# Coverage gate for the library crates of this workspace.
#
# Scope: crates/tw-app (the GPUI UI shell) is excluded because its code is
# bound to window/GPU state that cannot be exercised in a unit-test harness.
# The gate therefore applies to all library crates (tw-text, tw-editor-core,
# tw-typst-engine, tw-lsp, tw-symbols), which hold all business logic.
#
# Usage: scripts/coverage.sh [threshold]   (default threshold: 85)
set -euo pipefail

THRESHOLD="${1:-${COVERAGE_THRESHOLD:-85}}"

cd "$(dirname "$0")/.."

cargo llvm-cov \
  --workspace \
  --exclude tw-app \
  --fail-under-lines "$THRESHOLD" \
  --summary-only \
  "$@"
