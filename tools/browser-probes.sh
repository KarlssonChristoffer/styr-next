#!/usr/bin/env bash
# Run the five listener-free browser probes in workshop from a single commit.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
sha=$(git rev-parse --verify HEAD)
if [[ $# != 1 || $1 != "$sha" ]]; then
    echo "Expected the full checked-out commit: $sha" >&2
    exit 2
fi

scratch=$(mktemp -d /tmp/hub-styr-probes-XXXXXXXX)
trap 'rm -rf -- "$scratch"' EXIT
git archive "$sha" app tests tools/verify-probes.mjs | tar -x -C "$scratch"
echo "Building $sha"
npm ci --prefix "$scratch/app" --offline --no-audit --no-fund
RAYON_NUM_THREADS=2 npm run build --prefix "$scratch/app"
export NODE_PATH=/usr/local/lib/node_modules/@playwright/cli/node_modules
node "$scratch/tools/verify-probes.mjs" "$1" "$scratch" window read-thread approval-style take-back reply-redraw
