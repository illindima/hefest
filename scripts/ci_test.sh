#!/usr/bin/env bash
# ci_test.sh <cargo test arguments>: runs the tests, and turns failures into annotations on
# GitHub, which can be read without signing in.
set -o pipefail
log=$(mktemp)
cargo test --locked --no-fail-fast "$@" 2>&1 | tee "$log" && exit 0
grep -aE '^(test .*FAILED|error|thread .*panicked|.*signal:)' -A4 "$log" | head -c 3500 |
  sed 's/%/%25/g' | awk 'BEGIN{printf "::error::"}{printf "%s%%0A",$0}END{print ""}'
exit 1
