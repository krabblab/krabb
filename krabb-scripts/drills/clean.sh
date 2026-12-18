#!/usr/bin/env bash
# Walks a new user's first minutes on a fresh Linux machine: clean.sh METHOD
#
# METHOD is script, deb, or rpm. Run as root in a minimal container, it installs only what a
# person would install first, then runs itself again as an ordinary account to walk the rest:
# install, set up, hold a conversation, check health, back up and restore, and uninstall. The
# model is ollama.py on the host, reached through the host network, so the conversation is real
# but needs no model.
#
# The release, its installers, and its .deb and .rpm files come from KRABB_WALK, the folder the
# workflow mounts; KRABB_EXPECTED is the version they hold.

set -euo pipefail

ANSWER='Hello from a clean machine.'
ACCOUNT=walker

# The container is removed when the walk ends, so the daemon's log is shown before it goes.
fail() {
    if [ -f "$HOME/daemon.log" ]; then
        cat "$HOME/daemon.log" >&2
    fi

    echo "::error::$*" >&2
    exit 1
}

step() {
    printf '\n== %s\n' "$*"
}

# What a person adds to a minimal image before Krabb: the tools install.sh names, and the CA
# certificates on images that lack them. A server install already has them.
prerequisites() {
    local tool missing=()

    if command -v apt-get > /dev/null; then
        apt-get update -qq
        DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
            ca-certificates curl > /dev/null
        return
    fi

    # Each command the walk and install.sh need, with the package that brings it.
    for tool in curl:curl tar:tar gzip:gzip awk:gawk find:findutils useradd:shadow-utils \
        runuser:util-linux; do
        command -v "${tool%%:*}" > /dev/null || missing+=("${tool#*:}")
    done

    if [ ${#missing[@]} -gt 0 ]; then
        dnf install -y -q "${missing[@]}"
    fi
}

package_install() {
    case $1 in
        deb)
            DEBIAN_FRONTEND=noninteractive \
                apt-get install -y -qq "$KRABB_WALK"/packages/krabb_*.deb > /dev/null
            ;;

        rpm) dnf install -y -q "$KRABB_WALK"/packages/krabb-*.rpm ;;
    esac
}

package_remove() {
    local path

    case $1 in
        deb) apt-get remove -y -qq krabb > /dev/null ;;
        rpm) dnf remove -y -q krabb ;;
    esac

    for path in /usr/bin/krabb /usr/bin/krabb-daemon /usr/lib/krabb; do
        [ ! -e "$path" ] || fail "Removing the package left $path."
    done
}

# Minimal images lack jq, so reports are matched as text. The report is read whole first, since
# grep -q would stop reading early and fail the command still writing it.
healthy() {
    local report
    report=$(krabb --json "$1" < /dev/null) || { echo "$report" >&2; return 1; }

    grep -qE '"(health|status)": ?"healthy"' <<<"$report" && return 0

    echo "$report" >&2
    return 1
}

daemon_running() {
    local report

    for _ in $(seq 1 60); do
        report=$(krabb --json status < /dev/null) || true
        grep -qE '"daemon": ?"running"' <<<"$report" && return 0

        sleep 1
    done

    return 1
}

start_daemon() {
    krabb-daemon >> "$HOME/daemon.log" 2>&1 &
    DAEMON=$!
    daemon_running || fail "The daemon did not start."
}

stop_daemon() {
    kill "$DAEMON" 2> /dev/null || fail "The daemon stopped on its own."
    wait "$DAEMON" || true
}

converse() {
    local reply
    reply=$(krabb tui --once "Say hello." < /dev/null) || fail "The conversation failed: $reply"

    grep -qF "$ANSWER" <<<"$reply" || fail "Krabb answered something else: $reply"
    echo "$reply"
}

walk() {
    local method=$1 backup="$HOME/backup"

    # The installer puts Krabb in ~/.local/bin, which a fresh account's PATH may not hold yet.
    export PATH="$HOME/.local/bin:$PATH"
    export KRABB_BACKUP_PASSPHRASE=clean-machine-passphrase

    if [ "$method" = script ]; then
        step "Install with install.sh"
        sh "$KRABB_WALK/installers/install.sh"
    fi

    step "Check the version"
    krabb version < /dev/null | grep -qF "$KRABB_EXPECTED" ||
        fail "krabb version does not name $KRABB_EXPECTED."

    if [ "$method" != script ]; then
        step "Leave updates to the package manager"

        if krabb update < /dev/null > "$HOME/update.log" 2>&1; then
            fail "krabb update replaced binaries the package owns."
        fi

        grep -q "manages this Krabb" "$HOME/update.log" || {
            cat "$HOME/update.log"
            fail "krabb update did not point at the package manager."
        }
    fi

    step "Set up"
    krabb --json init < /dev/null > /dev/null
    krabb doctor < /dev/null
    healthy doctor || fail "Doctor found a new home unhealthy."

    step "Choose Ollama and the terminal client"
    krabb plugin install ollama tui --yes < /dev/null
    krabb config set 'provider="ollama"' < /dev/null
    krabb config set 'model="fixture"' < /dev/null

    step "Hold a conversation"
    start_daemon
    converse

    step "Check health"
    krabb status < /dev/null
    healthy status || fail "Krabb is not healthy."

    step "Back up while the daemon runs"
    krabb backup create --to "$backup" --include-secrets < /dev/null
    stop_daemon

    step "Start over and restore"
    rm -rf "$HOME/.config/krabb" "$HOME/.local/share/krabb" "$HOME/.local/state/krabb" \
        "$HOME/.cache/krabb"

    krabb backup restore "$backup" --yes < /dev/null
    healthy doctor || fail "Doctor found the restored home unhealthy."

    start_daemon
    converse
    stop_daemon

    if [ "$method" = script ]; then
        step "Uninstall"
        sh "$KRABB_WALK/installers/uninstall.sh" --purge --yes

        for path in "$HOME/.local/bin/krabb" "$HOME/.local/bin/krabb-daemon" \
            "$HOME/.config/krabb" "$HOME/.local/share/krabb" "$HOME/.local/state/krabb"; do
            [ ! -e "$path" ] || fail "Uninstall left $path."
        done
    fi
}

main() {
    local method=${1:-}

    case $method in
        script | deb | rpm) ;;
        *) echo "Usage: clean.sh script|deb|rpm" >&2; exit 2 ;;
    esac

    # The walk runs as an ordinary account, as people use Krabb; root only installs.
    if [ "$(id -u)" -ne 0 ]; then
        walk "$method"
        return
    fi

    step "Install the prerequisites"
    prerequisites
    useradd --create-home --shell /bin/bash "$ACCOUNT"

    if [ "$method" != script ]; then
        step "Install the $method package"
        package_install "$method"
    fi

    # The account may not reach the folder this script came from, so it runs a copy.
    install -m 755 "$0" /usr/local/bin/krabb-walk
    runuser -u "$ACCOUNT" -- env HOME="/home/$ACCOUNT" bash /usr/local/bin/krabb-walk "$method"

    if [ "$method" != script ]; then
        step "Remove the $method package"
        package_remove "$method"
    fi
}

main "$@"
