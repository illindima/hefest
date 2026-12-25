#!/usr/bin/env bash
# ci_test.sh <cargo test arguments>: runs the tests, and turns failures into annotations on
# GitHub, which can be read without signing in.
set -o pipefail
log=$(mktemp)
# A test that hangs would only end with the job, hours later and without a word: say which.
(
  sleep "${HANGS_AFTER:-1800}" > /dev/null 2>&1
  grep -aE 'has been running for over|Running |Doc-tests' "$log" | tail -4 | cut -c1-300 |
    awk 'BEGIN{printf "::error::The tests hang. "}{printf "%s%%0A",$0}END{print ""}'
) &
watch=$!
trap 'kill $watch 2>/dev/null' EXIT
cargo test --locked --no-fail-fast "$@" 2>&1 | tee "$log" && exit 0
grep -aE '^(test .*FAILED|error|thread .*panicked|.*signal:)' -A4 "$log" | head -c 3500 |
  sed 's/%/%25/g' | awk 'BEGIN{printf "::error::"}{printf "%s%%0A",$0}END{print ""}'
exit 1
