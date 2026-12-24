#!/usr/bin/env bash
# Exercise the real runner with small offline fixtures, without opening browsers or ports.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
fixture=$(mktemp -d /tmp/hub-styr-probe-test-XXXXXXXX)
trap 'rm -rf -- "$fixture"' EXIT
runner="$fixture/browser-probes.sh"
cp tools/browser-probes.sh "$runner"
mkdir -p "$fixture/repo/tools"
cp tools/probe-timeout.py "$fixture/repo/tools/"
export PROBE_HISTORY="$fixture/history"
mkdir "$PROBE_HISTORY"
cd "$fixture/repo"
git init -q
mkdir app tests
echo '{"name":"fixture","version":"1.0.0","scripts":{"build":"node -e 0"}}' > app/package.json
echo '{"name":"fixture","version":"1.0.0","lockfileVersion":3,"packages":{"":{"name":"fixture","version":"1.0.0"}}}' > app/package-lock.json
for probe in window read-thread approval-style take-back reply-redraw; do
    cat > "tests/$probe.test.cjs" <<'JS'
const fs = require("node:fs");
const probe = require("node:path").basename(__filename, ".test.cjs");
const scenario = process.env.PROBE_CASE;
const history = process.env.PROBE_HISTORY + "/" + probe;
if (scenario === "hang" && probe === "window") {
    const child = require("node:child_process").spawn(process.execPath, ["-e", "setTimeout(() => {}, 6000)"],
        { detached: true, stdio: "ignore" });
    fs.writeFileSync(process.env.PROBE_HISTORY + "/pid", String(child.pid));
    child.unref();
    setTimeout(() => {}, 4000);
}
if (scenario === "change-head" && probe === "reply-redraw") {
    require("node:child_process").execFileSync("git", ["-C", process.env.PROBE_FIXTURE, "update-ref", "HEAD", process.env.NEXT]);
}
if (scenario === "early" && probe === "window") process.exit(17);
if (scenario === "replay") {
    process.stdout.write(fs.readFileSync(history));
    return;
}
const pass = engine => {
    const sha = scenario === "wrong-report" ? "0".repeat(40) : process.env.PROBE_SHA;
    const line = ["PROBE_OK", probe, engine, sha, process.env.PROBE_RUN].filter(Boolean).join(" ");
    console.log(line);
    if (scenario === "complete") fs.appendFileSync(history, line + "\n");
};
pass("firefox");
pass("chrome");
const missing = (scenario === "missing" && probe === "take-back") ||
    (scenario === "missing-redraw" && probe === "reply-redraw");
if (!missing) pass("webkit");
if (scenario === "duplicate" && probe === "window") pass("chrome");
if (scenario === "late" && probe === "reply-redraw") process.exitCode = 19;
JS
done
git add app tests tools
git -c user.name=Fixture -c user.email=fixture@example.invalid commit -qm fixture
sha=$(git rev-parse HEAD)
export PROBE_FIXTURE="$PWD"
next=$(git -c user.name=Fixture -c user.email=fixture@example.invalid commit-tree 'HEAD^{tree}' -p HEAD -m next)
export NEXT="$next"
failed=0
expect_exit() {
    local rc=0
    PROBE_CASE="$1" bash "$runner" "$2" || rc=$?
    echo "$1 expected $3, got $rc"
    if [[ $rc != "$3" ]]; then
        failed=1
    fi
}

# An extra directory argument must never select an external build.
rc=0
bash "$runner" "$sha" "$fixture" || rc=$?
test "$rc" = 2
expect_exit mismatch 0000000000000000000000000000000000000000 2
expect_exit early "$sha" 17
expect_exit missing "$sha" 1
expect_exit missing-redraw "$sha" 1
expect_exit duplicate "$sha" 1
expect_exit late "$sha" 19
expect_exit complete "$sha" 0
expect_exit replay "$sha" 1
expect_exit wrong-report "$sha" 1
PROBE_TIMEOUT_SECONDS=2 expect_exit hang "$sha" 124
test -s "$PROBE_HISTORY/pid"
if [[ -e "/proc/$(cat "$PROBE_HISTORY/pid")" ]]; then
    echo "The detached fixture child survived the timeout" >&2
    failed=1
fi
expect_exit change-head "$sha" 2
test "$(git rev-parse HEAD)" = "$next"
git update-ref HEAD "$sha" "$next"
# Delete the invocation itself, not just one of the engine results.
sed -i 's/ take-back reply-redraw/ take-back/' "$runner"
expect_exit omitted "$sha" 1
exit "$failed"
