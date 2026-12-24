#!/usr/bin/env bash
# Exercise both Cargo invocations without starting the server.
set -euo pipefail
cd "$(dirname "$0")/.."
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
export scratch
cargo() {
    local minute=idle_minute_saves_read_receipts_before_a_crash
    case "$*" in
        "test --locked -p styrd -- --exact $minute --format pretty")
            touch "$scratch/timer"
            case ${scenario:?} in
                empty) return 0 ;;
                duplicate) echo "test $minute ... ok" ;;
                failed) return 101 ;;
            esac
            echo "test $minute ... ok" ;;
        "test --locked -p styrd -- --exact --skip $minute")
            touch "$scratch/rest"
            if [[ $scenario == other ]]; then return 42; fi ;;
        *) return 99 ;;
    esac
}
export -f cargo

expect() {
    local rc=0
    rm -f "$scratch/timer" "$scratch/rest"
    scenario=$1 bash tools/test-server.sh >"$scratch/output" 2>&1 || rc=$?
    [[ -f $scratch/timer && -f $scratch/rest && $rc == "$2" ]] || {
        echo "$1 expected both commands and exit $2, got $rc" >&2
        exit 1
    }
}
expect passed 0
expect empty 1
expect duplicate 1
expect failed 101
expect other 42
