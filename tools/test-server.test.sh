#!/usr/bin/env bash
# Exercise both Cargo invocations without starting the server.
set -euo pipefail
cd "$(dirname "$0")/.."
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
export scratch

# With arguments the runner replaces itself with Cargo, so only a program on PATH can observe them.
mkdir "$scratch/bin"
cat > "$scratch/bin/cargo" <<'SH'
#!/usr/bin/env bash
printf '<%s>\n' "$@" > "$scratch/arguments"
exit 33
SH
chmod +x "$scratch/bin/cargo"
rc=0
PATH="$scratch/bin:$PATH" bash tools/test-server.sh --test "two words" -- --exact '*' '' >"$scratch/output" 2>&1 || rc=$?
printf '<%s>\n' test --locked -p styrd --test "two words" -- --exact '*' '' > "$scratch/expected"
if [[ $rc != 33 ]] || ! cmp -s "$scratch/expected" "$scratch/arguments"; then
    echo "Expected every argument to reach Cargo unchanged and exit 33, got $rc" >&2
    exit 1
fi

cargo() {
    local minute=idle_minute_saves_read_receipts_before_a_crash
    [[ $# == 9 || $# == 8 ]] || return 99
    [[ $1 == test && $2 == --locked && $3 == -p && $4 == styrd && $5 == -- && $6 == --exact ]] || return 99
    if [[ $# == 9 && $7 == "$minute" && $8 == --format && $9 == pretty ]]; then
        touch "$scratch/timer"
        case ${scenario:?} in
            empty) return 0 ;;
            duplicate) echo "test $minute ... ok" ;;
            failed) return 101 ;;
        esac
        echo "test $minute ... ok"
    elif [[ $# == 8 && $7 == --skip && $8 == "$minute" ]]; then
        touch "$scratch/rest"
        if [[ $scenario == other ]]; then return 42; fi
    else
        return 99
    fi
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

# Signal only the runner while both Cargo jobs have a child at work. The children never outlive this test for long: they stop
# when its scratch folder goes, or after ten seconds. No PID is ever signalled except the runner's own.
work() {
    trap 'echo stopped >> "$scratch/ended"; exit' TERM
    local end=$((SECONDS + 10))
    sh -c 'echo "$PPID"' >> "$scratch/children"
    while [[ -d $scratch ]]; do
        if (( SECONDS >= end )); then echo expired >> "$scratch/ended"; exit; fi
        sleep 0.05
    done
}
lines() { if [[ -f $1 ]]; then grep -c '' "$1" || true; else echo 0; fi; }

# A shell cannot trap a signal that was ignored when it started, as INT is for a background job. Start from the defaults.
defaults='import os, signal, sys
for number in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP): signal.signal(number, signal.SIG_DFL)
os.execvp(sys.argv[1], sys.argv[1:])'

cancel() {
    local host=$1 signal=$2 expected=$3 rc=0 runner child i attempts=250
    rm -f "$scratch/children" "$scratch/ended"
    OSTYPE=$host python3 -c "$defaults" bash tools/test-server.sh >"$scratch/output" 2>&1 &
    runner=$!
    for ((i=0; i<attempts; i++)); do
        if [[ $(lines "$scratch/children") == 2 ]]; then break; fi
        sleep 0.02
    done
    # Never signal a saved PID after a timeout or after the runner has left this shell's job table.
    if (( i == attempts )) || [[ $(jobs -pr) != "$runner" ]]; then
        echo "$host $signal expected a running job with two Cargo children" >&2
        return 1
    fi
    kill -"$signal" "$runner"
    wait "$runner" || rc=$?
    if [[ $rc != "$expected" || $(lines "$scratch/children") != 2 ]]; then
        echo "$host $signal expected two Cargo children and exit $expected, got $rc" >&2
        exit 1
    fi
    if [[ $host == linux* ]]; then
        # The supervisor has reaped every descendant when it returns.
        while read -r child; do
            if kill -0 "$child" 2>/dev/null; then
                echo "Cargo descendant survived $signal" >&2
                exit 1
            fi
        done < "$scratch/children"
    else
        # Here orphans are reaped by the system at any later time, so a PID proves nothing. Each child tells how it ended.
        for ((i=0; i<600; i++)); do
            if [[ $(lines "$scratch/ended") == 2 ]]; then break; fi
            sleep 0.02
        done
        if [[ $(grep -Fxc stopped "$scratch/ended") != 2 ]]; then
            echo "$signal did not reach both Cargo process groups on $host" >&2
            exit 1
        fi
    fi
}
if [[ $OSTYPE == linux* ]]; then
    cargo() { work & wait; }
    export -f cargo work
    # "simulated" takes the runner's branch for other systems, on this Bash and kernel. It says nothing about
    # Bash 3 or process groups on a real Mac.
    for host in "$OSTYPE" simulated; do
        cancel "$host" TERM 143
        cancel "$host" INT 130
        cancel "$host" HUP 129
    done
fi
