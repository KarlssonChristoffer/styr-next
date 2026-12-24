#!/usr/bin/env bash
# Run the four listener-free browser probes in workshop from a single commit.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
sha=$(git rev-parse --verify HEAD)
if [[ $# != 1 || $1 != "$sha" ]]; then
    echo "Expected the full checked-out commit: $sha" >&2
    exit 2
fi

scratch=$(mktemp -d /tmp/hub-styr-probes-XXXXXXXX)
trap 'rm -rf -- "$scratch"' EXIT
git archive "$sha" app tests | tar -x -C "$scratch"
cd "$scratch"
echo "Building $sha"
npm ci --prefix app --offline --no-audit --no-fund
RAYON_NUM_THREADS=2 npm run build --prefix app
export NODE_PATH=/usr/local/lib/node_modules/@playwright/cli/node_modules
for probe in window read-thread approval-style take-back; do
    echo "Running $probe"
    node "tests/$probe.test.cjs"
done
echo "All four browser probes passed for $sha"
