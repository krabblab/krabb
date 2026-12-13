#!/usr/bin/env bash
set -euo pipefail

usage() {
    printf '%s\n' 'Usage: krabb-scripts/scratch.sh COMMAND [ARGUMENT...]'
    printf '%s\n' 'Run COMMAND with a fresh temporary directory and remove it afterwards, so files'
    printf '%s\n' 'that COMMAND leaves there do not pile up. The exit status is kept.'
}

if [[ "${1:-}" == '--help' || "${1:-}" == '-h' ]]; then
    usage
    exit 0
fi

if (($# == 0)); then
    usage >&2
    exit 2
fi

# Kept short: macOS already has a long TMPDIR, and Unix socket paths stop at 104 bytes.
base=${TMPDIR:-/tmp}
scratch=$(mktemp -d "${base%/}/k.XXXXXX")

# A folder a failed test left read-only must not turn a green run red.
trap 'chmod -R u+rwx "$scratch" 2>/dev/null || true; rm -rf "$scratch" 2>/dev/null || true' EXIT

# Rust reads TMPDIR on Unix and TMP or TEMP on Windows.
export TMPDIR=$scratch TMP=$scratch TEMP=$scratch

"$@"
