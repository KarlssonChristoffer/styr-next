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

# Signal only the runner. Both Cargo jobs and their children must be gone when it returns.
if [[ $OSTYPE == linux* ]]; then
    cargo() {
        sleep 15 &
        echo "$!" >> "$scratch/children"
        wait
    }
    export -f cargo
    bash tools/test-server.sh >"$scratch/stopped" 2>&1 &
    runner=$!
    for ((i=0; i<200; i++)); do
        if [[ -s $scratch/children && $(wc -l < "$scratch/children") == 2 ]]; then break; fi
        sleep 0.02
    done
    kill -TERM "$runner"
    rc=0
    wait "$runner" || rc=$?
    [[ $rc == 143 && $(wc -l < "$scratch/children") == 2 ]]
    while read -r child; do
        if kill -0 "$child" 2>/dev/null; then
            echo "Cargo descendant survived cancellation" >&2
            exit 1
        fi
    done < "$scratch/children"
fi
