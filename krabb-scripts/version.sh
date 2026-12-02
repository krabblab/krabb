#!/usr/bin/env bash
set -euo pipefail

# A dry run builds and tests Krabb at the version Plan chose, after the published one.
if [[ -n "${KRABB_BUILD_VERSION:-}" ]]; then
    printf '%s\n' "$KRABB_BUILD_VERSION"
    exit 0
fi

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)

version=$(awk '
    { sub(/\r$/, "") }
    /^\[/ { section = $0; next }
    section == "[workspace.package]" && /^version = "/ {
        gsub(/^version = "|"$/, "")
        print
        exit
    }
' "$root/Cargo.toml")

[[ -n "$version" ]] || {
    printf '%s\n' '[ERROR] Cargo.toml has no workspace version.' >&2
    exit 2
}

printf '%s\n' "$version"
