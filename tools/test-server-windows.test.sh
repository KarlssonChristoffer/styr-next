#!/usr/bin/env bash
# Exercise Git Bash job control without a terminal, Cargo, or a server.
set -euo pipefail
# Git for Windows 2.56.1 calls its Bash cygwin, earlier versions msys.
[[ $OSTYPE == msys* || $OSTYPE == cygwin* ]] || { echo "Run this test in Windows Git Bash, not $OSTYPE" >&2; exit 1; }
cd "$(dirname "$0")/.."
scratch=$(mktemp -d)
export scratch
runner=
control=

# Only the two jobs launched by this shell are signal targets. A saved PID
# alone can refer to a different process after an early exit.
running() {
    local job
    for job in $(jobs -pr); do
        if [[ $job == "$1" ]]; then return 0; fi
    done
    return 1
}

cleanup() {
    local pid
    for pid in "$runner" "$control"; do
        running "$pid" || continue
        kill -TERM "$pid" 2>/dev/null || true
        wait "$pid" 2>/dev/null || true
    done
    rm -rf -- "$scratch"
}
trap cleanup EXIT

# Each of the two Cargo calls has its own child. Even a broken runner can leave
# these fixtures running only briefly. Record both PIDs before signalling it.
cargo() {
    local job=minute
    if [[ $* == *--skip* ]]; then job=rest; fi
    sleep 10 &
    echo "$BASHPID $!" > "$scratch/$job.new"
    mv "$scratch/$job.new" "$scratch/$job"
    wait "$!"
    touch "$scratch/expired"
}
export -f cargo

# Background commands otherwise inherit an ignored INT in non-interactive Bash.
set -m
sleep 30 &
control=$!
for signal in TERM INT; do
    rm -f "$scratch/minute" "$scratch/rest"
    "$BASH" tools/test-server.sh </dev/null >"$scratch/log" 2>&1 &
    runner=$!
    for ((i=0; i<100; i++)); do
        if [[ -s $scratch/minute && -s $scratch/rest ]]; then break; fi
        sleep 0.05
    done
    [[ -s $scratch/minute && -s $scratch/rest ]] || { echo "$signal: jobs did not start"; exit 1; }
    running "$runner" || { echo "$signal: runner exited before cancellation"; exit 1; }
    kill -s "$signal" "$runner"
    rc=0
    wait "$runner" || rc=$?
    if running "$runner"; then echo "$signal: finished runner still selected"; exit 1; fi
    runner=
    expected=143
    if [[ $signal == INT ]]; then expected=130; fi
    [[ $rc == "$expected" && ! -e $scratch/expired ]] || { echo "$signal: expected prompt exit $expected, got $rc"; exit 1; }
    for job in minute rest; do
        read -r parent child < "$scratch/$job"
        for pid in "$parent" "$child"; do
            for ((i=0; i<20; i++)); do
                kill -0 "$pid" 2>/dev/null || break
                sleep 0.05
            done
            if kill -0 "$pid" 2>/dev/null; then
                echo "$signal: $job process $pid survived cancellation"
                exit 1
            fi
        done
    done
    running "$control" || { echo "$signal: unrelated job stopped"; exit 1; }
    echo "$signal: exit $rc, both jobs and children gone, unrelated job alive"
done
