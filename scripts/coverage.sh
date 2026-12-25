#!/usr/bin/env bash
# Coverage gate for the library crates of this workspace.
#
# Scope: the source of crates/tw-app (the GPUI UI shell) is left out of the
# report because its code is bound to window/GPU state that cannot be
# exercised in a unit-test harness. The gate therefore applies to all library
# crates (tw-text, tw-markup, tw-typst-engine, tw-lsp, tw-symbols), which
# hold all business logic.
#
# The exclusion is made at the report level (--ignore-filename-regex), never
# with --exclude: an excluded package is not built, yet cargo-llvm-cov still
# hands every binary it finds under target/llvm-cov-target to llvm-cov, so a
# stale tw-app binary would contribute the pre-change coverage maps of the
# library crates linked into it and read as uncovered lines.
#
# Usage: scripts/coverage.sh [threshold]   (default threshold: 85)
set -euo pipefail

THRESHOLD="${1:-${COVERAGE_THRESHOLD:-85}}"

cd "$(dirname "$0")/.."

cargo llvm-cov \
  --workspace \
  --ignore-filename-regex 'crates/tw-app/' \
  --fail-under-lines "$THRESHOLD" \
  --summary-only \
  "$@"
