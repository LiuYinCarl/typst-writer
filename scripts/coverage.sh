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
# The gate runs on stable and thresholds on line coverage only. Branch
# coverage in cargo-llvm-cov needs the nightly compiler (-Z llvm options),
# so it stays out of the gate: scripts/coverage-branches.sh is the opt-in
# observation path on nightly, and a --fail-under-branches gate can be
# added once a few rounds of numbers exist.
#
# Pure logic still living in tw-app (settings, export file names, bridge
# conversions, the agent CLI parser/headless compile, ...) is exercised by
# the headless UI tests and unit tests, but it is NOT part of this coverage
# percentage: the report excludes every tw-app source file. Moving that pure
# logic into the library crates is tracked by the architecture workstream
# and will fold it into this report naturally.
#
# Usage: scripts/coverage.sh [threshold]   (default threshold: 85)
set -euo pipefail

THRESHOLD="${1:-${COVERAGE_THRESHOLD:-85}}"

cd "$(dirname "$0")/.."

cargo llvm-cov \
  --workspace \
  --ignore-filename-regex '(^|[\\/])crates[\\/]tw-app[\\/]' \
  --fail-under-lines "$THRESHOLD" \
  --summary-only \
  "$@"
