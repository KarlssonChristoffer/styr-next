#!/bin/sh
# Run in the private preview directory after staging a reviewed UI build.
set -eu
cd "$HOME/.local/share/styr-preview"
is_version() {
    # Listed one by one because a range can include capitals in some locales.
    case $1 in *[!0123456789abcdef]*) return 1 ;; esac
    test "${#1}" = 8
}
version=${1:?expected eight-character UI commit}
is_version "$version" || { echo "Expected eight lowercase hex characters" >&2; exit 1; }
test -f "ui-$version/index.html"
# Protect trailing newlines in the link target from shell command substitution.
previous=$(readlink -n current && printf .)
previous=${previous%.}
if test "$previous" = "${previous#ui-}" || ! is_version "${previous#ui-}"; then
    echo "current must point to ui- followed by eight lowercase hex characters" >&2
    exit 1
fi
test -f "$previous/index.html"

# Staging may use another port. Both checks here must reach the service we restart.
export PREVIEW_TEST_PORT=18741
verify_release() {
    # Both the original Swedish verifier and the English one report each completed browser.
    result=0
    results=$(exec node "$1" "$2") || result=$?
    printf '%s\n' "$results"
    test "$result" = 0 || return 1
    for browser in chrome firefox webkit; do
        if ! printf '%s\n' "$results" | grep -Fxq "$browser $2 OK"; then
            echo "Missing $browser verification for $2" >&2
            return 1
        fi
    done
}

switch_to() {
    release=${1#ui-}
    # A release can bring its own browser expectations. A broken link must fail, not fall back.
    verifier=verify-$release.cjs
    test -e "$verifier" || test -L "$verifier" || verifier=verify.cjs
    ln -s "$1" ".next-$$" && mv -Tf ".next-$$" current &&
    systemctl --user restart styr-preview &&
    curl --max-time 5 --retry 5 --retry-connrefused --retry-delay 1 -fs -o /dev/null "http://127.0.0.1:$PREVIEW_TEST_PORT/" &&
    verify_release "$verifier" "$release"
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
