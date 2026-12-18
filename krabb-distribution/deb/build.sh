#!/usr/bin/env bash
# Builds a .deb from a Linux release archive: build.sh ARCHIVE OUT
#
# The package installs only the binaries. It sets up no service, since `krabb service install`
# does that per account, and it marks the binaries as the package's, so `krabb update` points
# at the package instead of replacing them.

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

case ${BASH_REMATCH[3]} in
    x86_64) architecture=amd64 ;;
    aarch64) architecture=arm64 ;;
esac

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

tar -xzf "$archive" -C "$work"
unpacked=$(find "$work" -mindepth 1 -maxdepth 1 -type d)
package="$work/package"

install -Dm755 -t "$package/usr/bin" "$unpacked/bin/krabb" "$unpacked/bin/krabb-daemon"
install -Dm644 -t "$package/usr/share/doc/krabb" "$unpacked/LICENSE" "$unpacked/NOTICE"
install -d "$package/usr/lib/krabb" "$package/DEBIAN"

printf '{"by": "The deb package", "update": ""}\n' > "$package/usr/lib/krabb/krabb.managed"

cat > "$package/DEBIAN/control" <<CONTROL
Package: krabb
Version: $version
Architecture: $architecture
Maintainer: Francesco Sardone <francesco@airscript.it>
Depends: libc6 (>= 2.28), libgcc-s1
Section: utils
Priority: optional
Homepage: https://krabb.sh
Description: Small, self-hosted agent
 Krabb answers in your terminal and your chat apps, with the model you choose.
CONTROL

mkdir -p "$out"
dpkg-deb --root-owner-group -Zxz --build "$package" "$out/krabb_${version}_$architecture.deb"
