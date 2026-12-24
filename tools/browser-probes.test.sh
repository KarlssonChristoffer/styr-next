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
for probe in window read-thread approval-style take-back reply-redraw; do
    cat > "tests/$probe.test.cjs" <<'JS'
const probe = require("node:path").basename(__filename, ".test.cjs");
const scenario = process.env.PROBE_CASE;
if (scenario === "early" && probe === "window") process.exit(17);
const pass = engine => console.log("PROBE_OK", probe, engine);
pass("firefox");
pass("chrome");
const missing = (scenario === "missing" && probe === "take-back") ||
    (scenario === "missing-redraw" && probe === "reply-redraw");
if (!missing) pass("webkit");
if (scenario === "duplicate" && probe === "window") pass("chrome");
if (scenario === "late" && probe === "take-back") process.exitCode = 19;
JS
done
git add app tests
git -c user.name=Fixture -c user.email=fixture@example.invalid commit -qm fixture
sha=$(git rev-parse HEAD)
failed=0
expect_exit() {
    local rc=0
    PROBE_CASE="$1" bash "$runner" "$2" || rc=$?
    echo "$1 expected $3, got $rc"
    if [[ $rc != "$3" ]]; then
        failed=1
    fi
}

expect_exit mismatch 0000000000000000000000000000000000000000 2
expect_exit early "$sha" 17
expect_exit missing "$sha" 1
expect_exit missing-redraw "$sha" 1
expect_exit duplicate "$sha" 1
expect_exit late "$sha" 19
expect_exit complete "$sha" 0
exit "$failed"
