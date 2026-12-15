#!/usr/bin/env bash
# Prepares the build context of the Krabb image in OUT.
#
#   context.sh release DIR VERSION OUT
#       DIR holds the Linux release archives and SHA256SUMS of VERSION. Each archive is
#       checked against SHA256SUMS before its binaries are used.
#   context.sh build DIR OUT
#       DIR holds one folder per Linux target triple with the krabb and krabb-daemon
#       binaries a CI build produced.
#
# OUT gets the Dockerfile's inputs: amd64/ and arm64/ with both binaries, plus the
# launcher and health check. A missing architecture is left out, which only a test build
# tolerates.

set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)

die() {
    printf '%s\n' "$*" >&2
    exit 1
}

# The Docker architecture name for a Linux target triple.
architecture() {
    case "$1" in
        x86_64-unknown-linux-gnu) echo amd64 ;;
        aarch64-unknown-linux-gnu) echo arm64 ;;
        *) return 1 ;;
    esac
}

place() {
    local binaries=$1 arch=$2

    [ -x "$binaries/krabb" ] && [ -x "$binaries/krabb-daemon" ] ||
        die "$binaries lacks the krabb and krabb-daemon binaries."

    mkdir -p "$out/$arch"
    cp "$binaries/krabb" "$binaries/krabb-daemon" "$out/$arch/"
}

from_release() {
    local dir=$1 version=$2 found=0

    [ -f "$dir/SHA256SUMS" ] || die "$dir has no SHA256SUMS."

    for triple in x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu; do
        local archive="krabb-v$version-$triple.tar.gz"

        # Releases before 0.2 publish Krabb's archive only under its old name.
        [ -f "$dir/$archive" ] || archive="krabb-core-v$version-$triple.tar.gz"
        [ -f "$dir/$archive" ] || continue

        # Only the archive's own line is checked, so a release folder may hold other files.
        (cd "$dir" && grep -E "  $archive\$" SHA256SUMS | sha256sum --check --strict --quiet) ||
            die "$archive does not match SHA256SUMS."

        local unpacked
        unpacked=$(mktemp -d)
        tar -xzf "$dir/$archive" -C "$unpacked"
        place "$unpacked"/*/bin "$(architecture "$triple")"
        rm -rf "$unpacked"
        found=$((found + 1))
    done

    [ "$found" -gt 0 ] || die "$dir holds no Linux archive of Krabb $version."
}

from_build() {
    local dir=$1 found=0

    for triple in x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu; do
        [ -d "$dir/$triple" ] || continue
        chmod +x "$dir/$triple/krabb" "$dir/$triple/krabb-daemon"
        place "$dir/$triple" "$(architecture "$triple")"
        found=$((found + 1))
    done

    [ "$found" -gt 0 ] || die "$dir holds no Linux build of Krabb."
}

case "${1:-}" in
    release)
        [ $# -eq 4 ] || die 'Usage: context.sh release DIR VERSION OUT'
        out=$4
        mkdir -p "$out"
        from_release "$2" "$3"
        ;;

    build)
        [ $# -eq 3 ] || die 'Usage: context.sh build DIR OUT'
        out=$3
        mkdir -p "$out"
        from_build "$2"
        ;;

    *)
        die 'Usage: context.sh release DIR VERSION OUT, or context.sh build DIR OUT'
        ;;
esac

cp "$here/Dockerfile" "$here/entrypoint.sh" "$here/health.sh" "$out/"
