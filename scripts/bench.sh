#!/usr/bin/env bash
# Quantitative performance baseline (issue-tracked work; measures, never
# gates). Runs the edit-path bench example in release mode: per-keystroke
# main-thread components (rope materialization, document statistics, hash,
# outline, position conversion, didChange payload) and the engine
# compile-and-render landing for 10 KB / 100 KB / 1 MB documents.
#
# The release profile matters: debug builds measure typst layout orders of
# magnitude slower than production. A full run takes a few minutes (the
# 1 MB document compiles dominate).
#
# Usage: scripts/bench.sh
set -euo pipefail

cd "$(dirname "$0")/.."

cargo run --release -p tw-app --example edit-path-bench
