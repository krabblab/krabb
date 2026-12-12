#!/usr/bin/env bash
set -euo pipefail

usage() {
    printf '%s\n' 'Usage: krabb-scripts/scratch.sh COMMAND [ARGUMENT...]'
    printf '%s\n' 'Run COMMAND with a fresh temporary directory and remove it afterwards, so'
    printf '%s\n' 'folders that tests leave behind do not pile up. The exit status is kept.'
}

if [[ "${1:-}" == '--help' || "${1:-}" == '-h' ]]; then
    usage
    exit 0
fi

if (($# == 0)); then
    usage >&2
    exit 2
fi

scratch=$(mktemp -d "${TMPDIR:-/tmp}/krabb-test.XXXXXX")

trap 'rm -rf "$scratch"' EXIT

# Rust reads TMPDIR on Unix and TMP or TEMP on Windows.
export TMPDIR=$scratch TMP=$scratch TEMP=$scratch

status=0
"$@" || status=$?

exit "$status"
