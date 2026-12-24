#!/usr/bin/env bash
# Verify failure handling without changing the caller's checkout.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
runner="$PWD/tools/browser-probes.sh"
fixture=$(mktemp -d /tmp/hub-styr-probe-test-XXXXXXXX)
trap 'rm -rf -- "$fixture"' EXIT
git archive HEAD app | tar -x -C "$fixture"
cd "$fixture"
git init -q
mkdir tests
echo 'process.exit(17)' > tests/window.test.cjs
git add app tests
git -c user.name=Fixture -c user.email=fixture@example.invalid commit -qm fixture

expect_failure() {
    local rc=0
    bash "$runner" "$1" || rc=$?
    if [[ $rc != "$2" ]]; then
        echo "Expected exit $2, got $rc" >&2
        exit 1
    fi
}

expect_failure 0000000000000000000000000000000000000000 2
expect_failure "$(git rev-parse HEAD)" 17
