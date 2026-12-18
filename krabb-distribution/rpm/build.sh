#!/usr/bin/env bash
# Builds an .rpm from a Linux release archive: build.sh ARCHIVE OUT
#
# Like the .deb, the package installs only the binaries, sets up no service, and marks the
# binaries as the package's, so `krabb update` points at the package instead of replacing them.

set -euo pipefail

archive=$1
out=$2

name=$(basename "$archive" .tar.gz)
pattern='^krabb-v([0-9]+\.[0-9]+\.[0-9]+)(-rc\.[0-9]+)?-(x86_64|aarch64)-unknown-linux-gnu$'

if [[ ! "$name" =~ $pattern ]]; then
    echo "$archive is not a Krabb release archive for Linux." >&2
    exit 2
fi

# A tilde sorts a release candidate before its release, as both dpkg and rpm compare versions.
version=${BASH_REMATCH[1]}${BASH_REMATCH[2]/-/\~}
architecture=${BASH_REMATCH[3]}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

tar -xzf "$archive" -C "$work"
unpacked=$(find "$work" -mindepth 1 -maxdepth 1 -type d)

rpmbuild -bb --quiet --target "$architecture" \
    --define "_topdir $work/rpm" \
    --define "krabb_version $version" \
    --define "krabb_unpacked $unpacked" \
    "$(dirname "$0")/krabb.spec"

mkdir -p "$out"
cp "$work/rpm/RPMS/$architecture/krabb-$version-1.$architecture.rpm" "$out/"
