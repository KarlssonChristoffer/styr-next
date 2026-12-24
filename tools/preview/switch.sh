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

# Only replace the expected link. Preserve trailing newlines when comparing targets.
points_to() {
    actual=$(readlink -n "$1" && printf .) && test "$actual" = "$2."
}

pending=
switch_to() {
    # Never follow a pre-existing directory link or clean up a name we failed to create.
    if ! points_to current "$1"; then
        points_to current "$3" || return 1
        ln -sT "$1" "$2" || return 1
        pending=$2
        points_to current "$3" && points_to "$2" "$1" && mv -Tf "$2" current || return 1
        pending=
    fi
    release=${1#ui-}
    # A release can bring its own browser expectations. A broken link must fail, not fall back.
    verifier=verify-$release.cjs
    test -e "$verifier" || test -L "$verifier" || verifier=verify.cjs
    systemctl --user restart styr-preview &&
    curl --max-time 5 --retry 5 --retry-connrefused --retry-delay 1 -fs -o /dev/null "http://127.0.0.1:$PREVIEW_TEST_PORT/" &&
    verify_release "$verifier" "$release"
}

cleanup() {
    if test -n "$1" && points_to "$1" "$2"; then
        rm -f "$1" || echo "Could not remove temporary link $1" >&2
    fi
}

rollback() {
    status=$?
    trap '' HUP INT TERM
    trap - EXIT
    # Recovery has its own link and never depends on removing a failed promotion's link.
    abandoned=$pending
    pending=
    if switch_to "$previous" ".restore-$$" "ui-$version"; then
        echo "Restored and verified $previous" >&2
    else
        status=2
        echo "Rollback failed for $previous. Check current and the preview service." >&2
    fi
    cleanup "$abandoned" "ui-$version"
    cleanup "$pending" "$previous"
    exit "$status"
}

trap rollback EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
switch_to "ui-$version" ".next-$$" "$previous" || exit 1
trap - EXIT HUP INT TERM
echo "Verified $version"
