#!/usr/bin/env bash
# Keep the real minute-long retry running while Cargo runs the other server tests.
set -euo pipefail

# Leave target selection, name filters and libtest options to Cargo.
if (( $# )); then
    exec cargo test --locked -p styrd "$@"
fi

# Linux can also reap detached grandchildren. Source this script once under
# the same supervisor that owns each workshop step, without a time limit.
if [[ $OSTYPE == linux* ]]; then
    if [[ $0 == "${BASH_SOURCE[0]}" ]]; then
        exec python3 tools/probe-timeout.py --no-timeout bash -c 'source tools/test-server.sh'
    fi
else
    # In other Bash environments give each job its own process group. Only
    # signal the jobs started here, including the test binaries below Cargo.
    set -m
    stop() {
        trap '' TERM INT HUP
        local group
        while read -r group; do
            kill -TERM -- "-$group" 2>/dev/null || true
        done < <(jobs -pr)
        wait || true
        exit "$1"
    }
    trap 'stop 143' TERM
    trap 'stop 130' INT
    trap 'stop 129' HUP
fi

minute=idle_minute_saves_read_receipts_before_a_crash
# Select complementary sets across the same targets. Even a renamed or ignored
# timer must fail here instead of turning an empty selection into a green run.
run_minute() {
    local output status=0
    output=$(cargo test --locked -p styrd -- --exact "$minute" --format pretty) || status=$?
    if (( status )); then
        printf '%s\n' "$output"
        return "$status"
    fi
    if [[ $(grep -Fxc "test $minute ... ok" <<< "$output") != 1 ]]; then
        echo "Expected exactly one successful $minute" >&2
        return 1
    fi
    echo "test $minute ... ok"
}

run_minute &
pid=$!
rest=0
timer=0
cargo test --locked -p styrd -- --exact --skip "$minute" &
wait "$!" || rest=$?
wait "$pid" || timer=$?
if (( rest )); then exit "$rest"; fi
exit "$timer"
