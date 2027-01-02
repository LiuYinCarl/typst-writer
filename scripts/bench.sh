#!/usr/bin/env bash
# Performance test suite entry point. Builds and runs the release benchmark
# suite: edit path, markup transforms, engine cold/warm compile-and-render
# landings, PDF export, preview bitmap conversion, and font picker filtering.
# Every scenario prints median/p95/min/max and checks a generous absolute
# budget; exceeding a budget exits non-zero. Pass --full for the 1 MB stress
# scenarios, --json <path> for a machine-readable report, or
# --baseline <path> / --write-baseline <path> to track a machine's numbers.
# --baseline validates the baseline metadata (suite/schema always, os/arch/
# profile/version unless --allow-cross-platform) and fails when no scenarios
# overlap; --write-baseline refuses filtered/failing runs and writes atomically.
#
# The release profile matters: debug builds measure typst layout orders of
# magnitude slower than production and the suite refuses them by default.
# The first build can take several minutes; a run takes roughly 5-20 seconds
# (longer with --full).
#
# Usage: scripts/bench.sh [--full] [--only <substr>] [--json <path>]
#                         [--baseline <path>] [--write-baseline <path>]
#                         [--allow-cross-platform] [--tolerance <factor>]
#                         [--allow-debug]
set -euo pipefail

cd "$(dirname "$0")/.."

cargo run --release -p tw-app --example perf-suite -- "$@"
