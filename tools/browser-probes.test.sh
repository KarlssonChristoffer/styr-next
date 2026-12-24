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
echo '{"name":"fixture","version":"1.0.0","scripts":{"build":"node build.cjs"}}' > app/package.json
echo '{"name":"fixture","version":"1.0.0","lockfileVersion":3,"packages":{"":{"name":"fixture","version":"1.0.0"}}}' > app/package-lock.json
# Stand in for a browser: a detached child that would outlive its parent, but always expires by itself.
cat > tests/detach.cjs <<'JS'
const fs = require("node:fs");
module.exports = scratch => {
    const child = require("node:child_process").spawn(process.execPath, ["-e", "setTimeout(() => {}, 6000)"],
        { detached: true, stdio: "ignore" });
    child.unref();
    const file = process.env.PROBE_RUNNING;
    fs.writeFileSync(file + ".new", [scratch, process.ppid, process.pid, child.pid].join("\n") + "\n");
    fs.renameSync(file + ".new", file);
};
JS
cat > app/build.cjs <<'JS'
if (process.env.PROBE_CASE === "build") {
    require("../tests/detach.cjs")(require("node:path").dirname(__dirname));
    setTimeout(() => {}, 4000);
}
JS
for probe in window read-thread approval-style take-back reply-redraw; do
    cat > "tests/$probe.test.cjs" <<'JS'
const fs = require("node:fs");
const probe = require("node:path").basename(__filename, ".test.cjs");
const scenario = process.env.PROBE_CASE;
const history = process.env.PROBE_HISTORY + "/" + probe;
if (probe === "window" && ["hang", "detached-success", "detached-failure", "oversized"].includes(scenario)) {
    require("./detach.cjs")(process.cwd());
    if (scenario === "hang" || scenario === "oversized") setTimeout(() => {}, 4000);
    if (scenario === "detached-failure") process.exitCode = 23;
    // More than the verifier accepts from one probe.
    if (scenario === "oversized") process.stdout.write("x".repeat(2 * 1024 * 1024) + "\n");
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

# Every process and the private export recorded by detach.cjs must be gone when the runner returns.
expect_clean() {
    local scratch supervisor pids pid
    if [[ ! -s $PROBE_RUNNING ]]; then
        echo "$1 never started its detached child" >&2
        failed=1
        return
    fi
    { read -r scratch; read -r supervisor; mapfile -t pids; } < "$PROBE_RUNNING"
    for pid in "$supervisor" "${pids[@]}"; do
        if [[ -e /proc/$pid ]]; then
            echo "$1 left process $pid running" >&2
            failed=1
        fi
    done
    if [[ -e $scratch ]]; then
        echo "$1 left its private export" >&2
        failed=1
    fi
}

# Signal the runner, its supervisor or the whole group (Ctrl-C) while the detached child is running.
expect_cancel() {
    local scenario=$1 target=$2 signal=$3 expected=$4 name="$1-$2-$3" rc=0 job pid
    export PROBE_RUNNING="$fixture/running-$name"
    # Job control gives the runner its own process group and keeps INT enabled in the background.
    set -m
    PROBE_CASE="$scenario" bash "$runner" "$sha" &
    job=$!
    set +m
    for _ in {1..200}; do
        [[ ! -s $PROBE_RUNNING ]] || break
        sleep 0.05
    done
    if [[ -s $PROBE_RUNNING ]]; then
        pid=$job
        if [[ $target == supervisor ]]; then
            pid=$(sed -n 2p "$PROBE_RUNNING")
            # Never signal a process that is not this fixture's supervisor.
            grep -qaF tools/probe-timeout.py "/proc/$pid/cmdline"
        elif [[ $target == group ]]; then
            pid=-$job
        fi
        kill -s "$signal" -- "$pid"
    fi
    wait "$job" || rc=$?
    echo "$name expected $expected, got $rc"
    if [[ $rc != "$expected" ]]; then
        failed=1
    fi
    expect_clean "$name"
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
for case in hang:124 detached-success:0 detached-failure:23 oversized:1; do
    export PROBE_RUNNING="$fixture/running-${case%:*}"
    PROBE_TIMEOUT_SECONDS=2 expect_exit "${case%:*}" "$sha" "${case#*:}"
    expect_clean "${case%:*}"
done
expect_cancel hang runner TERM 143
expect_cancel hang runner INT 130
expect_cancel hang supervisor TERM 143
expect_cancel hang supervisor INT 130
expect_cancel hang group INT 130
expect_cancel build runner TERM 143
expect_cancel build runner INT 130
expect_exit change-head "$sha" 2
test "$(git rev-parse HEAD)" = "$next"
git update-ref HEAD "$sha" "$next"
# Delete the invocation itself, not just one of the engine results.
sed -i 's/ take-back reply-redraw/ take-back/' "$runner"
expect_exit omitted "$sha" 1
exit "$failed"
