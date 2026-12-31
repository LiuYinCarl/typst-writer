#!/usr/bin/env bash
# Observation-only branch coverage for the library crates.
#
# cargo-llvm-cov's --branch needs the nightly compiler, so this is an opt-in
# companion to scripts/coverage.sh (which stays on stable and gates on line
# coverage). It reports line + branch numbers for the same scope as the
# gate -- workspace library crates, tw-app excluded via --ignore-filename-regex
# for the reason documented there -- and sets no threshold. Install the
# nightly toolchain once with: rustup toolchain install nightly --profile minimal
#
# Usage: scripts/coverage-branches.sh
set -euo pipefail

cd "$(dirname "$0")/.."

cargo +nightly llvm-cov \
  --workspace \
  --ignore-filename-regex 'crates/tw-app/' \
  --branch \
  --summary-only \
  "$@"
