#!/bin/sh
# Run in the private preview directory after staging a reviewed UI build.
set -eu
cd "$HOME/.local/share/styr-preview"
version=${1:?expected eight-character UI commit}
printf '%s\n' "$version" | grep -Eq '^[0-9a-f]{8}$'
test "${#version}" = 8
test -f "ui-$version/index.html"
previous=$(readlink current)
switch_to() {
    ln -s "$1" ".next-$$" && mv -Tf ".next-$$" current &&
    systemctl --user restart styr-preview &&
    curl --retry 5 --retry-connrefused --retry-delay 1 -fs -o /dev/null http://127.0.0.1:18741/
}
if switch_to "ui-$version" && node verify.cjs "$version"; then
    echo "Verified $version"
else
    echo "Restoring $previous" >&2
    switch_to "$previous"
    node verify.cjs "${previous#ui-}"
    exit 1
fi
