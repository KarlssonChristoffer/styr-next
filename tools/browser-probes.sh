#!/usr/bin/env bash
# Run the five listener-free browser probes in workshop from a single commit.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
sha=$(git rev-parse --verify HEAD)
if [[ $# != 1 || $1 != "$sha" ]]; then
    echo "Expected the full checked-out commit: $sha" >&2
    exit 2
fi

stopped=
child=
# Tell the current step to stop. Ignore further signals so cleanup always completes.
stop() {
    trap '' TERM INT HUP
    stopped=$1
    [[ -z $child ]] || kill -TERM "$child" 2>/dev/null || true
}
trap 'stop 143' TERM
trap 'stop 130' INT
trap 'stop 129' HUP

# Bash delays signals during a foreground command, so wait for the step in the background.
# The supervisor returns only after every descendant is gone, which makes removing the export safe.
supervise() {
    local rc=0
    [[ -z $stopped ]] || exit "$stopped"
    python3 "$scratch/tools/probe-timeout.py" --no-timeout "$@" <&0 &
    child=$!
    # A signal may have arrived before child was set.
    [[ -z $stopped ]] || kill -TERM "$child" 2>/dev/null || true
    wait "$child" || rc=$?
    if [[ -n $stopped ]]; then
        # The signal interrupted wait. Wait again for the cleanup itself.
        wait "$child" || true
        exit "$stopped"
    fi
    child=
    return "$rc"
}

scratch=$(mktemp -d /tmp/hub-styr-probes-XXXXXXXX)
trap 'rm -rf -- "$scratch"' EXIT
git archive "$sha" app tests tools/probe-timeout.py | tar -x -C "$scratch"
echo "Building $sha"
supervise npm ci --prefix "$scratch/app" --offline --no-audit --no-fund
RAYON_NUM_THREADS=2 supervise npm run build --prefix "$scratch/app"
export NODE_PATH=/usr/local/lib/node_modules/@playwright/cli/node_modules
export TMPDIR="$scratch"
supervise node --input-type=module - "$1" "$scratch" window read-thread approval-style take-back reply-redraw <<'JS'
// Validate the current checkout and the complete matrix independently of the shell's probe list.
import { execFileSync, spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";

const [sha, cwd, ...probes] = process.argv.slice(2);
const run = randomUUID();
const expected = new Set(["window", "read-thread", "approval-style", "take-back", "reply-redraw"]);
const engines = ["firefox", "chrome", "webkit"];

function fail(message, code = 1) {
  console.error(message);
  process.exit(code);
}

function checkHead() {
  const head = execFileSync("git", ["rev-parse", "--verify", "HEAD"], { encoding: "utf8" }).trim();
  if (sha !== head) fail("The checkout does not match the reviewed commit", 2);
}

checkHead();
for (const probe of probes) {
  if (!expected.delete(probe)) fail("Unexpected or repeated probe: " + probe);
  console.log("Running", probe);
  const child = spawnSync("python3", ["tools/probe-timeout.py", process.execPath, "tests/" + probe + ".test.cjs"], {
    cwd,
    env: { ...process.env, PROBE_SHA: sha, PROBE_RUN: run },
    stdio: ["ignore", "pipe", "inherit"],
    encoding: "utf8",
  });
  if (child.error) throw child.error;
  process.stdout.write(child.stdout);
  if (child.status !== 0) fail(probe + " failed", child.status ?? 1);

  const missing = new Set(engines.map(engine => `PROBE_OK ${probe} ${engine} ${sha} ${run}`));
  for (const line of child.stdout.split(/\r?\n/)) {
    if (/^\s*PROBE_OK\b/.test(line) && !missing.delete(line)) fail(probe + " reported a stale, duplicate or unexpected result");
  }
  if (missing.size) fail("Missing results: " + [...missing].join(", "));
}
if (expected.size) fail("Missing probes: " + [...expected].join(", "));
checkHead();
console.log(`All five browser probes passed for ${sha} (15 results, run ${run})`);
JS
