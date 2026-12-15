#!/bin/sh
# Starts krabb and krabb-daemon in the Krabb image. Both commands in /usr/local/bin link
# here, and the binaries they run live in /usr/local/lib/krabb. Every command, including
# one started with `docker exec`, passes through here, so all of them see the same keys.
#
# A `KRABB_<NAME>_FILE` variable is read into `KRABB_<NAME>` first, replacing any value it
# had, so Docker, Podman, and Kubernetes secrets mounted as files reach Krabb without their
# values sitting in the container's definition.

set -eu

name=$(basename "$0")

case "$name" in
    krabb | krabb-daemon) ;;
    *)
        echo "Run krabb or krabb-daemon." >&2
        exit 2
        ;;
esac

# Variables are read NUL-separated, so a value spanning lines cannot pose as a name.
names=$(env -0 | sed -zn 's/^\(KRABB_[A-Z0-9_]*\)_FILE=.*/\1/p' | tr '\0' '\n')

for variable in $names; do
    path=$(printenv "${variable}_FILE")

    if [ ! -r "$path" ]; then
        echo "Cannot read ${variable}_FILE at $path. Mount the secret file there." >&2
        exit 1
    fi

    value=$(cat "$path")
    export "$variable=$value"
    unset "${variable}_FILE"
done

exec "/usr/local/lib/krabb/$name" "$@"
