#!/bin/sh
# Run in the private preview directory after staging a reviewed UI build.
set -eu
cd "$HOME/.local/share/styr-preview"
version=${1:?expected eight-character UI commit}
printf '%s\n' "$version" | grep -Eq '^[0-9a-f]{8}$'
test "${#version}" = 8
test -f "ui-$version/index.html"
previous=$(readlink current)
test -f "$previous/index.html"

# Staging may use another port. Both checks here must reach the service we restart.
export PREVIEW_TEST_PORT=18741
switch_to() {
    name=${1##*/}
    ln -s "$1" ".next-$$" && mv -Tf ".next-$$" current &&
    systemctl --user restart styr-preview &&
    curl --max-time 5 --retry 5 --retry-connrefused --retry-delay 1 -fs -o /dev/null "http://127.0.0.1:$PREVIEW_TEST_PORT/" &&
    node verify.cjs "${name#ui-}"
}

rollback() {
    status=$?
    trap '' HUP INT TERM
    trap - EXIT
    # An interruption between ln and mv may have left this temporary link.
    rm -f ".next-$$"
    if switch_to "$previous"; then
        echo "Restored and verified $previous" >&2
    else
        echo "Rollback failed for $previous. Check current and the preview service." >&2
    fi
    exit "$status"
}

trap rollback EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
switch_to "ui-$version" || exit 1
trap - EXIT HUP INT TERM
echo "Verified $version"
