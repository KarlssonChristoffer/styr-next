#!/bin/sh
# Run in the private preview directory after staging a reviewed UI build.
set -eu
# Lost output must neither kill the script nor change its result.
trap '' PIPE
report() { printf '%s\n' "$1" >&2 || :; }

cd "$HOME/.local/share/styr-preview" || exit 1
is_version() {
    # Listed one by one because a range can include capitals in some locales.
    case $1 in *[!0123456789abcdef]*) return 1 ;; esac
    test "${#1}" = 8
}
version=${1-}
is_version "$version" || { report "Expected eight lowercase hex characters"; exit 1; }
test -f "ui-$version/index.html"
# Protect trailing newlines in the link target from shell command substitution.
previous=$(readlink -n current && printf .)
previous=${previous%.}
if test "$previous" = "${previous#ui-}" || ! is_version "${previous#ui-}"; then
    report "current must point to ui- followed by eight lowercase hex characters"
    exit 1
fi
test -f "$previous/index.html"

# Staging may use another port. Both checks here must reach the service we restart.
export PREVIEW_TEST_PORT=18741
verify_release() {
    # Both the original Swedish verifier and the English one report each completed browser.
    result=0
    results=$(exec node "$1" "$2") || result=$?
    printf '%s\n' "$results" || :
    test "$result" = 0 || return 1
    for browser in chrome firefox webkit; do
        if ! printf '%s\n' "$results" | grep -Fxq "$browser $2 OK"; then
            report "Missing $browser verification for $2"
            return 1
        fi
    done
}

# Only replace the expected link. Preserve trailing newlines when comparing targets.
points_to() {
    actual=$(readlink -n "$1" && printf .) && test "$actual" = "$2."
}

switch_to() {
    # Never follow a pre-existing directory link.
    if ! points_to current "$1"; then
        points_to current "$3" || return 1
        ln -sT "$1" "$2" || return 1
        points_to current "$3" && points_to "$2" "$1" && mv -Tf "$2" current || return 1
    fi
    release=${1#ui-}
    # A release can bring its own browser expectations. A broken link must fail, not fall back.
    verifier=verify-$release.cjs
    test -e "$verifier" || test -L "$verifier" || verifier=verify.cjs
    systemctl --user restart styr-preview &&
    curl --max-time 5 --retry 5 --retry-connrefused --retry-delay 1 -fs -o /dev/null "http://127.0.0.1:$PREVIEW_TEST_PORT/" &&
    verify_release "$verifier" "$release" || return 1
    # The link may have changed during the checks. Only the requested target counts.
    points_to current "$1" || { report "current no longer points to $1"; return 1; }
}

rollback() {
    # Signal traps call this directly, so a signal arriving on entry starts recovery instead of ending it.
    trap '' HUP INT TERM
    trap - EXIT
    set +e
    status=$1
    # Recovery has its own link and never depends on what a failed promotion left behind.
    if switch_to "$previous" ".restore-$$" "ui-$version"; then
        report "Restored and verified $previous"
    else
        status=2
        report "Rollback failed for $previous. Check current and the preview service."
    fi
    # A matching name and target do not prove that a path is ours. Report it, never remove it.
    for leftover in ".next-$$" ".restore-$$"; do
        if test -e "$leftover" || test -L "$leftover"; then
            report "Left temporary path $leftover. Inspect it before removing it."
        fi
    done
    exit "$status"
}

trap 'rollback 1' EXIT
trap 'rollback 129' HUP
trap 'rollback 130' INT
trap 'rollback 143' TERM
switch_to "ui-$version" ".next-$$" "$previous" || exit 1
# The switch is complete. A late signal must not leave a status that says otherwise.
trap '' HUP INT TERM
trap - EXIT
printf '%s\n' "Verified $version" || :
exit 0
