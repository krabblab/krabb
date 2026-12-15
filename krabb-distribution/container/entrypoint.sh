#!/bin/sh
# Starts a command in the Krabb image. A `KRABB_<NAME>_FILE` variable is read into
# `KRABB_<NAME>` first, so Docker, Podman, and Kubernetes secrets mounted as files reach
# Krabb without their values ever sitting in the container's definition.
#
# `krabb-entrypoint health` exits 0 only while the daemon runs, for health checks.

set -eu

if [ "${1:-}" = health ]; then
    krabb status --json | grep -Eq '"daemon": *"running"'
    exit
fi

for name in $(env | sed -n 's/^\(KRABB_[A-Z0-9_]*\)_FILE=.*/\1/p'); do
    path=$(printenv "${name}_FILE")

    if [ ! -r "$path" ]; then
        echo "Cannot read ${name}_FILE at $path. Mount the secret file there." >&2
        exit 1
    fi

    value=$(cat "$path")
    export "$name=$value"
    unset "${name}_FILE"
done

exec "$@"
